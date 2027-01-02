use crate::store::{app_data_dir, append_log};
use crate::types::{AppSettings, VpnConnectionState, VpnStatus};
use anyhow::{anyhow, Context, Result};
use rand::Rng;
use regex::Regex;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const OPENVPN_DOWNLOADS_URL: &str = "https://openvpn.net/community-downloads/";
const OPENVPN_RELEASE_PREFIX: &str = "https://swupdate.openvpn.org/community/releases/";

#[derive(Debug, Clone)]
pub struct OpenVpnReleaseInfo {
    pub version: String,
    pub revision: String,
    pub file_name: String,
    pub download_url: String,
}

#[derive(Debug, Clone)]
pub enum OpenVpnUpdateCheck {
    UpToDate {
        installed: String,
        latest: String,
    },
    UpdateAvailable {
        installed: String,
        latest: OpenVpnReleaseInfo,
    },
    NotInstalled {
        latest: OpenVpnReleaseInfo,
    },
}

const COMMON_OPENVPN_PATHS: &[&str] = &[
    r"C:\Program Files\OpenVPN\bin\openvpn.exe",
    r"C:\Program Files (x86)\OpenVPN\bin\openvpn.exe",
];

pub fn vpn_dir() -> PathBuf {
    app_data_dir().join("vpn")
}

pub fn stored_config_path() -> PathBuf {
    vpn_dir().join("client.ovpn")
}

pub fn auth_file_path() -> PathBuf {
    vpn_dir().join("auth-user-pass.txt")
}

pub fn ovpn_log_path() -> PathBuf {
    vpn_dir().join("ovpn.log")
}

fn mgmt_pw_path() -> PathBuf {
    vpn_dir().join("mgmt-rust.pw")
}

fn mgmt_state_path() -> PathBuf {
    vpn_dir().join("rust-mgmt.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedMgmt {
    port: u16,
    password: String,
    pid: Option<u32>,
}

pub fn detect_openvpn() -> Option<String> {
    let mut cmd = Command::new("where");
    cmd.arg("openvpn");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            for line in txt.lines() {
                let p = line.trim();
                if p.to_ascii_lowercase().ends_with("openvpn.exe")
                    && !p.to_ascii_lowercase().contains("openvpnconnect")
                    && Path::new(p).exists()
                {
                    return Some(p.to_string());
                }
            }
        }
    }
    for &p in COMMON_OPENVPN_PATHS {
        if Path::new(p).exists() {
            return Some(p.to_string());
        }
    }
    None
}

pub fn parse_openvpn_version(output: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)\bOpenVPN\s+(\d+\.\d+\.\d+)").unwrap());
    re.captures(output).map(|c| c[1].to_string())
}

pub fn detect_openvpn_version(exe_path: &str) -> Option<String> {
    let mut cmd = Command::new(exe_path);
    cmd.arg("--version");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    parse_openvpn_version(&combined)
}

fn target_openvpn_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86") {
        "x86"
    } else {
        "amd64"
    }
}

pub fn parse_latest_openvpn_msi(html: &str, arch: &str) -> Option<OpenVpnReleaseInfo> {
    let pat = format!(
        r#"https://swupdate\.openvpn\.org/community/releases/(OpenVPN-(\d+\.\d+\.\d+)-(I(\d+))-{}\.msi)"#,
        regex::escape(arch)
    );
    let re = Regex::new(&pat).ok()?;
    let mut best: Option<(Version, u32, OpenVpnReleaseInfo)> = None;
    for cap in re.captures_iter(html) {
        let url = cap[0].to_string();
        if !url.starts_with(OPENVPN_RELEASE_PREFIX) || !url.ends_with(".msi") {
            continue;
        }
        let file_name = cap[1].to_string();
        let ver_str = cap[2].to_string();
        let rev_str = cap[3].to_string();
        let rev_num = cap[4].parse::<u32>().unwrap_or(0);
        let Ok(ver) = Version::parse(&ver_str) else {
            continue;
        };
        let is_newer = match &best {
            None => true,
            Some((bver, brev, _)) => ver > *bver || (ver == *bver && rev_num > *brev),
        };
        if is_newer {
            best = Some((
                ver,
                rev_num,
                OpenVpnReleaseInfo {
                    version: ver_str,
                    revision: rev_str,
                    file_name,
                    download_url: url,
                },
            ));
        }
    }
    best.map(|(_, _, info)| info)
}

pub async fn check_openvpn_update(installed_version: Option<String>) -> Result<OpenVpnUpdateCheck> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("Nightfeed/3.0")
        .build()?;
    let html = client
        .get(OPENVPN_DOWNLOADS_URL)
        .send()
        .await
        .context("Failed to reach openvpn.net")?
        .error_for_status()
        .context("openvpn.net returned an error")?
        .text()
        .await?;

    let arch = target_openvpn_arch();
    let latest = parse_latest_openvpn_msi(&html, arch).ok_or_else(|| {
        anyhow!(
            "Could not find an official OpenVPN {} Windows MSI on openvpn.net",
            arch
        )
    })?;

    match installed_version {
        None => Ok(OpenVpnUpdateCheck::NotInstalled { latest }),
        Some(inst) => {
            let inst_ver = Version::parse(inst.trim()).ok();
            let lat_ver = Version::parse(latest.version.trim()).ok();
            match (inst_ver, lat_ver) {
                (Some(iv), Some(lv)) if lv > iv => Ok(OpenVpnUpdateCheck::UpdateAvailable {
                    installed: inst,
                    latest,
                }),
                _ => Ok(OpenVpnUpdateCheck::UpToDate {
                    installed: inst,
                    latest: latest.version,
                }),
            }
        }
    }
}

pub async fn download_openvpn_msi(
    info: &OpenVpnReleaseInfo,
    on_progress: impl Fn(u8) + Send + 'static,
) -> Result<PathBuf> {
    if !info.download_url.starts_with(OPENVPN_RELEASE_PREFIX)
        || !info.download_url.ends_with(".msi")
    {
        return Err(anyhow!("Refused untrusted OpenVPN download URL"));
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .user_agent("Nightfeed/3.0")
        .build()?;
    let mut resp = client
        .get(&info.download_url)
        .send()
        .await
        .context("Failed to start OpenVPN MSI download")?
        .error_for_status()?;

    let total = resp.content_length().unwrap_or(0);
    let temp_dir = std::env::temp_dir().join("nightfeed-updates");
    fs::create_dir_all(&temp_dir)?;
    let safe_name: String = info
        .file_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let dest = temp_dir.join(if safe_name.ends_with(".msi") {
        safe_name
    } else {
        format!("OpenVPN-{}.msi", info.version)
    });
    let tmp = dest.with_extension("msi.part");

    let mut file = fs::File::create(&tmp)?;
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 255;
    let mut header_buf = Vec::with_capacity(8);

    while let Some(chunk) = resp.chunk().await? {
        if header_buf.len() < 4 {
            let need = 4 - header_buf.len();
            header_buf.extend_from_slice(&chunk[..chunk.len().min(need)]);
        }
        file.write_all(&chunk)?;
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
    drop(file);

    // Verify OLE Compound File magic bytes (D0 CF 11 E0) expected for a valid Windows MSI
    if header_buf.as_slice() != [0xD0, 0xCF, 0x11, 0xE0] {
        let _ = fs::remove_file(&tmp);
        return Err(anyhow!(
            "Downloaded file is not a valid Windows MSI installer"
        ));
    }

    let _ = fs::remove_file(&dest);
    fs::rename(&tmp, &dest)?;
    on_progress(100);
    append_log(
        "vpn",
        &format!("Downloaded OpenVPN {} installer to {}", info.version, dest.display()),
    );
    Ok(dest)
}

pub fn launch_openvpn_installer(msi_path: &Path) -> Result<()> {
    if !msi_path.is_file() {
        return Err(anyhow!("OpenVPN installer file not found"));
    }
    append_log(
        "vpn",
        &format!("Launching OpenVPN MSI installer: {}", msi_path.display()),
    );
    Command::new("msiexec.exe")
        .arg("/i")
        .arg(msi_path)
        .spawn()
        .context("Failed to launch msiexec.exe")?;
    Ok(())
}

pub fn import_ovpn_config(src: &Path) -> Result<(String, String)> {
    fs::create_dir_all(vpn_dir())?;
    let dest = stored_config_path();
    let raw = fs::read_to_string(src)?;
    let sanitized = sanitize_ovpn_for_split_tunnel(&raw);
    fs::write(&dest, sanitized)?;
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("client.ovpn")
        .to_string();
    Ok((dest.to_string_lossy().to_string(), name))
}

fn sanitize_ovpn_for_split_tunnel(text: &str) -> String {
    text.lines()
        .map(|line| {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
                return line.to_string();
            }
            let lower = t.to_ascii_lowercase();
            let strip = lower.starts_with("redirect-gateway")
                || lower.starts_with("redirect-private")
                || lower.starts_with("block-outside-dns")
                || lower.starts_with("route 0.0.0.0")
                || lower.starts_with("route 128.0.0.0")
                || lower.starts_with("route-ipv6 ::/0")
                || lower.starts_with("dhcp-option dns")
                || lower.starts_with("dhcp-option domain");
            if strip {
                format!("# nightfeed-split {}", line)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_gateway_from_log(text: &str) -> Option<String> {
    static GW_PATS: OnceLock<Vec<Regex>> = OnceLock::new();
    let pats = GW_PATS.get_or_init(|| {
        [
            r"(?i)route-gateway\s+(\d{1,3}(?:\.\d{1,3}){3})",
            r"(?i)PUSH_REPLY.*route-gateway\s+(\d{1,3}(?:\.\d{1,3}){3})",
            r"(?i)ifconfig\s+\d{1,3}(?:\.\d{1,3}){3}\s+(\d{1,3}(?:\.\d{1,3}){3})",
        ]
        .into_iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    });
    for re in pats {
        if let Some(cap) = re.captures_iter(text).last() {
            let gw = cap[1].to_string();
            if !gw.starts_with("127.") && gw != "0.0.0.0" {
                return Some(gw);
            }
        }
    }
    None
}

/// Apply the exact Windows split-tunnel routing used by Nightfeed Electron:
/// keeps TAP at high metric (so Plex/Live TV/browsing stay on LAN), adds a high-metric
/// 0.0.0.0/0 route on TAP so VPN-bound torrent sockets can reach seeders, and disables
/// WeakHostSend on LAN NICs. Reuses the `NightfeedSplitTunnel` scheduled task if present
/// (no UAC prompt when already installed by Electron).
fn apply_windows_split_tunnel(vpn_ip: &str, gateway: Option<&str>) {
    if vpn_ip.trim().is_empty() {
        return;
    }
    let dir = vpn_dir();
    let _ = fs::create_dir_all(&dir);
    let ip_file = dir.join("split-ip.txt");
    let script_file = dir.join("split-tunnel.ps1");
    let vbs_file = dir.join("split-tunnel-hidden.vbs");
    let _ = fs::write(&ip_file, format!("{}\n{}\n", vpn_ip.trim(), gateway.unwrap_or("").trim()));
    {
        let vbs = "Set sh = CreateObject(\"WScript.Shell\")\r\nps1 = Left(WScript.ScriptFullName, InStrRev(WScript.ScriptFullName, \"\\\")) & \"split-tunnel.ps1\"\r\nsh.Run \"powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"\"\" & ps1 & \"\"\"\", 0, True\r\n";
        let _ = fs::write(&vbs_file, vbs);
    }
    {
        let ps = r#"$ErrorActionPreference = 'SilentlyContinue'
$dir = Split-Path -Parent $MyInvocation.MyCommand.Path
$req = Join-Path $dir 'split-ip.txt'
if (-not (Test-Path $req)) { exit 0 }
$lines = @(Get-Content -Path $req -Encoding UTF8)
$ip = ([string]$lines[0]).Trim()
$gw = ''
if ($lines.Count -gt 1) { $gw = ([string]$lines[1]).Trim() }
if (-not $ip) { exit 0 }
$addr = Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.IPAddress -eq $ip } | Select-Object -First 1
if (-not $addr) { exit 0 }
$if = $addr.InterfaceIndex
Set-NetIPInterface -InterfaceIndex $if -AddressFamily IPv4 -InterfaceMetric 4500 | Out-Null
foreach ($pfx in @('0.0.0.0/1','128.0.0.0/1','::/1','8000::/1')) {
  Get-NetRoute -InterfaceIndex $if -DestinationPrefix $pfx | Remove-NetRoute -Confirm:$false
}
# Purge any stale persistent 0.0.0.0/0 routes on the VPN adapter (old VPN gateways black-hole traffic!).
Get-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -PolicyStore PersistentStore | Remove-NetRoute -Confirm:$false
$hop = $gw
if (-not $hop -or $hop -eq '0.0.0.0') {
  $hop = (Get-NetRoute -InterfaceIndex $if -AddressFamily IPv4 |
    Where-Object { $_.NextHop -ne '0.0.0.0' -and $_.DestinationPrefix -notmatch '^224\.' } |
    Select-Object -First 1).NextHop
}
if ($hop) {
  Get-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' |
    Where-Object { $_.NextHop -ne $hop } |
    Remove-NetRoute -Confirm:$false
  $def = Get-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' |
    Where-Object { $_.NextHop -eq $hop } | Select-Object -First 1
  if ($def) {
    Set-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -NextHop $hop -RouteMetric 5000 -PolicyStore ActiveStore | Out-Null
  } else {
    New-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -NextHop $hop -RouteMetric 5000 -PolicyStore ActiveStore | Out-Null
  }
} else {
  $def = Get-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' | Select-Object -First 1
  if ($def) {
    Set-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -RouteMetric 5000 -PolicyStore ActiveStore | Out-Null
  }
}
Get-NetRoute -DestinationPrefix '0.0.0.0/0' -AddressFamily IPv4 |
  ForEach-Object {
    Set-NetIPInterface -InterfaceIndex $_.InterfaceIndex -AddressFamily IPv4 -WeakHostSend Disabled | Out-Null
  }
Set-NetIPInterface -InterfaceIndex $if -AddressFamily IPv4 -WeakHostSend Disabled | Out-Null
"#;
        let _ = fs::write(&script_file, ps);
    }

    // Try running directly first (only when already elevated — avoids pointless extra spawn)
    if process_is_elevated() {
        let mut direct = Command::new("powershell.exe");
        direct.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
            &script_file.to_string_lossy(),
        ]);
        #[cfg(windows)]
        direct.creation_flags(CREATE_NO_WINDOW);
        let _ = direct.output();
        return;
    }

    // Trigger pre-registered NightfeedSplitTunnel scheduled task (elevated, zero UAC prompt!)
    if split_task_exists() {
        let mut run = Command::new("schtasks");
        run.args(["/Run", "/TN", "NightfeedSplitTunnel"]);
        #[cfg(windows)]
        run.creation_flags(CREATE_NO_WINDOW);
        let _ = run.output();
    }
}

fn split_task_uses_console() -> bool {
    let mut q = Command::new("schtasks");
    q.args(["/Query", "/TN", "NightfeedSplitTunnel", "/XML"]);
    #[cfg(windows)]
    q.creation_flags(CREATE_NO_WINDOW);
    if let Ok(out) = q.output() {
        if out.status.success() {
            let xml = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            return xml.contains("powershell") && !xml.contains("wscript");
        }
    }
    false
}

fn split_tunnel_already_ok(if_idx: u32, expected_gw: Option<&str>) -> bool {
    let gw_filter = expected_gw.unwrap_or("").replace('\'', "");
    let out = hidden_ps(&format!(
        "$if = {}; $gw = '{}'; $nic = Get-NetIPInterface -InterfaceIndex $if -AddressFamily IPv4 -ErrorAction SilentlyContinue; $defs = @(Get-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue); $persist = @(Get-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -PolicyStore PersistentStore -ErrorAction SilentlyContinue); $hijack = Get-NetRoute -InterfaceIndex $if -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/1','128.0.0.0/1' -ErrorAction SilentlyContinue; $badWeak = Get-NetRoute -DestinationPrefix '0.0.0.0/0' -AddressFamily IPv4 -ErrorAction SilentlyContinue | ForEach-Object {{ Get-NetIPInterface -InterfaceIndex $_.InterfaceIndex -AddressFamily IPv4 -ErrorAction SilentlyContinue }} | Where-Object {{ $_.WeakHostSend -eq 'Enabled' }}; $gwOk = (-not $gw) -or ($defs.Count -eq 1 -and $defs[0].NextHop -eq $gw); if ($nic -and $nic.InterfaceMetric -ge 4000 -and $nic.WeakHostSend -eq 'Disabled' -and $defs.Count -eq 1 -and $defs[0].RouteMetric -ge 4000 -and $gwOk -and $persist.Count -eq 0 -and -not $hijack -and -not $badWeak) {{ 'OK' }}",
        if_idx, gw_filter
    ));
    matches!(out.as_deref(), Some("OK"))
}

fn hidden_ps(script: &str) -> Option<String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn split_task_exists() -> bool {
    let mut q = Command::new("schtasks");
    q.args(["/Query", "/TN", "NightfeedSplitTunnel"]);
    #[cfg(windows)]
    q.creation_flags(CREATE_NO_WINDOW);
    matches!(q.output(), Ok(o) if o.status.success())
}

fn process_is_elevated() -> bool {
    let mut cmd = Command::new("net");
    cmd.arg("session");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    matches!(cmd.output(), Ok(o) if o.status.success())
}

/// `Some("nexthop metric N")` when the VPN adapter has an IPv4 default route. Without one,
/// Windows rejects every VPN-bound torrent socket (WSAENETUNREACH) → 0 peers.
fn vpn_default_route(if_idx: u32) -> Option<String> {
    let out = hidden_ps(&format!(
        "(Get-NetRoute -InterfaceIndex {} -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | ForEach-Object {{ \"$($_.NextHop) metric $($_.RouteMetric)\" }}) -join ', '",
        if_idx
    ))?;
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// One-time registration of the elevated `NightfeedSplitTunnel` task using windowless
/// `wscript.exe` so future VPN connects run with ZERO UAC prompts and ZERO flashing consoles.
fn register_split_task_elevated() {
    let dir = vpn_dir();
    let ps1 = dir.join("split-tunnel.ps1");
    let vbs = dir.join("split-tunnel-hidden.vbs");
    let install = dir.join("install-split.ps1");
    let vbs_body = "Set sh = CreateObject(\"WScript.Shell\")\r\nps1 = Left(WScript.ScriptFullName, InStrRev(WScript.ScriptFullName, \"\\\")) & \"split-tunnel.ps1\"\r\nsh.Run \"powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"\"\" & ps1 & \"\"\"\", 0, True\r\n";
    let _ = fs::write(&vbs, vbs_body);
    let ps1_s = ps1.to_string_lossy().replace('\'', "''");
    let vbs_s = vbs.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ps1 = '{ps1_s}'\r\n$vbs = '{vbs_s}'\r\n& powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File $ps1\r\n$task = 'NightfeedSplitTunnel'\r\n$arg = '//B //Nologo \"' + $vbs + '\"'\r\n$action = New-ScheduledTaskAction -Execute 'wscript.exe' -Argument $arg\r\n$principal = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive -RunLevel Highest\r\n$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable\r\nRegister-ScheduledTask -TaskName $task -Action $action -Principal $principal -Settings $settings -Force | Out-Null\r\n"
    );
    if fs::write(&install, script).is_err() {
        return;
    }
    let install_s = install.to_string_lossy().replace('\'', "''");
    if process_is_elevated() {
        let _ = hidden_ps(&format!("& powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File '{install_s}'"));
    } else {
        let _ = hidden_ps(&format!(
            "Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-WindowStyle','Hidden','-File','{install_s}') -Verb RunAs -WindowStyle Hidden -Wait"
        ));
    }
}

/// Route-related OpenVPN log lines for diagnostics (auth tokens redacted).
fn openvpn_route_lines(log: &str) -> Vec<String> {
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let tok = TOKEN.get_or_init(|| Regex::new(r"(?i)(auth-token(?:-user)?)\s+[^,\s]+").unwrap());
    log.lines()
        .filter(|l| {
            let u = l.to_ascii_uppercase();
            u.contains("ROUTE") || u.contains("WARNING") || u.contains("ERROR") || u.contains("DCO") || u.contains("TAP-WIN")
        })
        .map(|l| tok.replace_all(l.trim(), "$1 [redacted]").chars().take(300).collect())
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn resolve_config_path(settings: &AppSettings) -> Option<PathBuf> {
    if !settings.vpn_config_path.trim().is_empty() {
        let p = PathBuf::from(&settings.vpn_config_path);
        if p.exists() {
            return Some(p);
        }
    }
    let stored = stored_config_path();
    if stored.exists() {
        return Some(stored);
    }
    None
}

fn is_usable_vpn_ip(ip: &str) -> bool {
    if ip.is_empty() || ip == "0.0.0.0" || ip.starts_with("127.") {
        return false;
    }
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let last = parts[3].parse::<u8>().unwrap_or(0);
    last != 0 && last != 255
}

fn parse_ip_from_log(text: &str) -> Option<String> {
    static PATS: OnceLock<Vec<Regex>> = OnceLock::new();
    let pats = PATS.get_or_init(|| {
        [
            r"(?i)CONNECTED,SUCCESS,(\d{1,3}(?:\.\d{1,3}){3})",
            r"(?i)ASSIGN_IP,,(\d{1,3}(?:\.\d{1,3}){3})",
            r"(?i)DHCP IP/netmask of\s+(\d{1,3}(?:\.\d{1,3}){3})",
            r"(?i)ifconfig\s+(\d{1,3}(?:\.\d{1,3}){3})\s+",
            r"(?i)net_addr_v4_add:\s*(\d{1,3}(?:\.\d{1,3}){3})/",
            r"(?i)local\s+IPv4:\s*(\d{1,3}(?:\.\d{1,3}){3})",
        ]
        .into_iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    });
    for re in pats {
        if let Some(cap) = re.captures_iter(text).last() {
            let ip = cap[1].to_string();
            if is_usable_vpn_ip(&ip) {
                return Some(ip);
            }
        }
    }
    None
}

fn log_indicates_connected(text: &str) -> bool {
    count_connected_events(text) > 0
}

fn count_connected_events(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            line.contains("Initialization Sequence Completed")
                || line.contains("CONNECTED,SUCCESS,")
        })
        .count()
}

/// Pure-Rust, zero-subprocess lookup of the live IPv4 address currently assigned to a
/// Windows network adapter (e.g. "OpenVPN TAP-Windows6"). Used to detect IP changes after
/// an OpenVPN `ping-restart` / `SIGUSR1` without spawning PowerShell.
#[cfg(windows)]
fn live_adapter_ipv4(adapter_name: Option<&str>, if_index: Option<u32>) -> Option<String> {
    use librqbit_dualstack_sockets::BindDevice;
    if let Some(name) = adapter_name.filter(|s| !s.trim().is_empty()) {
        if let Ok(bd) = BindDevice::new_from_name(name) {
            if let Some(v4) = bd.ipv4() {
                let s = v4.to_string();
                if is_usable_vpn_ip(&s) {
                    return Some(s);
                }
            }
        }
    }
    if let Some(idx) = if_index.filter(|&i| i > 0) {
        if let Ok(bd) = BindDevice::new_from_name(&idx.to_string()) {
            if let Some(v4) = bd.ipv4() {
                let s = v4.to_string();
                if is_usable_vpn_ip(&s) {
                    return Some(s);
                }
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn live_adapter_ipv4(_adapter_name: Option<&str>, _if_index: Option<u32>) -> Option<String> {
    None
}

#[cfg(windows)]
fn ip_is_live_on_any_adapter(ip: &str) -> bool {
    librqbit_dualstack_sockets::BindDevice::new_from_name(ip).is_ok()
}

#[cfg(not(windows))]
fn ip_is_live_on_any_adapter(_ip: &str) -> bool {
    true
}

/// Resolve Windows interface index + friendly adapter name (for `librqbit` `bind_device_name`)
/// given the assigned VPN IPv4 address.
fn windows_adapter_for_ip(ip: &str) -> (Option<u32>, Option<String>) {
    let safe_ip = ip.replace('\'', "");
    let script = format!(
        "$a = Get-NetIPAddress -AddressFamily IPv4 -IPAddress '{}' -ErrorAction SilentlyContinue | Select-Object -First 1; if ($a) {{ Write-Output \"$($a.InterfaceIndex)|$($a.InterfaceAlias)\" }}",
        safe_ip
    );
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-Command", &script]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(out) = cmd.output() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Some((idx_s, alias)) = s.split_once('|') {
            let idx = idx_s.trim().parse::<u32>().ok().filter(|&n| n > 0);
            let name = if alias.trim().is_empty() {
                None
            } else {
                Some(alias.trim().to_string())
            };
            return (idx, name);
        }
    }
    (None, None)
}

fn encode_utf16le_z(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((s.len() + 1) * 2);
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn start_via_interactive_service(cwd: &str, options: &str) -> Result<u32> {
    let mut sc = Command::new("sc.exe");
    sc.args(["start", "OpenVPNServiceInteractive"]);
    #[cfg(windows)]
    sc.creation_flags(CREATE_NO_WINDOW);
    let _ = sc.output();

    let mut pipe = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(r"\\.\pipe\openvpn\service")?;
    let mut payload = Vec::new();
    payload.extend_from_slice(&encode_utf16le_z(cwd));
    payload.extend_from_slice(&encode_utf16le_z(options));
    payload.extend_from_slice(&encode_utf16le_z(""));
    pipe.write_all(&payload)?;
    pipe.flush()?;

    let mut buf = vec![0u8; 8192];
    let n = pipe.read(&mut buf)?;
    let u16s: Vec<u16> = buf[..n]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let reply = String::from_utf16_lossy(&u16s);
    let lines: Vec<&str> = reply
        .split(['\0', '\r', '\n'])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if lines.len() >= 2 && (lines[0] == "0x00000000" || lines.join(" ").to_ascii_lowercase().contains("process id")) {
        let hex_str = lines[1].trim_start_matches("0x").trim_start_matches("0X");
        if let Ok(pid) = u32::from_str_radix(hex_str, 16) {
            if pid > 0 {
                return Ok(pid);
            }
        }
    }
    Err(anyhow!(
        "OpenVPN Interactive Service: {}",
        lines.join(" — ")
    ))
}

fn start_elevated(exe: &str, args: &[String], work_dir: &Path) -> Result<u32> {
    let pid_file = work_dir.join("rust-elevate.pid");
    let arg_file = work_dir.join("rust-elevate-args.json");
    let _ = fs::remove_file(&pid_file);
    fs::write(&arg_file, serde_json::to_string(args)?)?;
    let script = format!(
        "$a = @(Get-Content -Raw -Encoding UTF8 '{}' | ConvertFrom-Json); $p = Start-Process -FilePath '{}' -ArgumentList $a -WorkingDirectory '{}' -Verb RunAs -WindowStyle Hidden -PassThru; if ($p) {{ Set-Content -Path '{}' -Value ([string]$p.Id) -Encoding ASCII }}",
        arg_file.to_string_lossy().replace('\'', "''"),
        exe.replace('\'', "''"),
        work_dir.to_string_lossy().replace('\'', "''"),
        pid_file.to_string_lossy().replace('\'', "''"),
    );
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-Command", &script]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let _ = cmd.output();
    if let Ok(raw) = fs::read_to_string(&pid_file) {
        if let Ok(pid) = raw.trim().parse::<u32>() {
            if pid > 0 {
                return Ok(pid);
            }
        }
    }
    Err(anyhow!(
        "Could not start OpenVPN (UAC cancelled or Interactive Service unavailable)"
    ))
}

fn is_pid_alive(pid: u32) -> bool {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FI", &format!("PID eq {}", pid), "/NH"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(out) = cmd.output() {
        let s = String::from_utf8_lossy(&out.stdout);
        return s.contains(&pid.to_string());
    }
    false
}

fn kill_pid(pid: u32) {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/F"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let _ = cmd.output();
}

fn count_openvpn_processes() -> usize {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FI", "IMAGENAME eq openvpn.exe", "/NH"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(out) = cmd.output() {
        let s = String::from_utf8_lossy(&out.stdout);
        return s
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains("openvpn.exe"))
            .count();
    }
    0
}

fn pick_free_local_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(25341)
}

fn generate_mgmt_password() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill(&mut bytes);
    hex::encode(bytes)
}

/// Sends `signal <sig>` over OpenVPN's local TCP management interface.
/// Used for clean shutdown (`SIGTERM`) and in-place soft-reconnect (`SIGUSR1`) even when
/// OpenVPN was spawned as SYSTEM by OpenVPNServiceInteractive.
fn send_management_signal(port: u16, password: &str, signal: &str) -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(1500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(1200)));

    let mut buf = [0u8; 1024];
    let mut acc = String::new();
    for _ in 0..6 {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                let up = acc.to_ascii_uppercase();
                if up.contains("ENTER PASSWORD:") {
                    if stream
                        .write_all(format!("{}\r\n", password).as_bytes())
                        .is_err()
                    {
                        return false;
                    }
                    let _ = stream.flush();
                    acc.clear();
                    for _ in 0..6 {
                        match stream.read(&mut buf) {
                            Ok(0) => break,
                            Ok(m) => {
                                acc.push_str(&String::from_utf8_lossy(&buf[..m]));
                                let u2 = acc.to_ascii_uppercase();
                                if u2.contains("SUCCESS") || u2.contains(">INFO:") {
                                    break;
                                }
                                if u2.contains("ERROR:") {
                                    return false;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    break;
                }
                if up.contains(">INFO:") || up.contains("SUCCESS") {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    if stream
        .write_all(format!("signal {}\r\n", signal).as_bytes())
        .is_err()
    {
        return false;
    }
    let _ = stream.flush();
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = stream.read(&mut buf);
    true
}

fn send_management_sigterm(port: u16, password: &str) -> bool {
    send_management_signal(port, password, "SIGTERM")
}

fn send_management_sigusr1(port: u16, password: &str) -> bool {
    send_management_signal(port, password, "SIGUSR1")
}

fn stop_openvpn_gracefully(mgmt: Option<(u16, String)>, pid: Option<u32>) {
    if let Some((port, pw)) = mgmt {
        let sent = send_management_sigterm(port, &pw);
        if sent {
            append_log("vpn", &format!("Sent SIGTERM to OpenVPN management port {}", port));
        }
        if let Some(p) = pid {
            for _ in 0..14 {
                if !is_pid_alive(p) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        } else if sent {
            std::thread::sleep(Duration::from_millis(350));
        }
    }
    if let Some(p) = pid {
        if is_pid_alive(p) {
            kill_pid(p);
        }
    }
}

fn save_mgmt_state(port: u16, password: &str, pid: Option<u32>) {
    let st = PersistedMgmt {
        port,
        password: password.to_string(),
        pid,
    };
    if let Ok(json) = serde_json::to_string(&st) {
        let _ = fs::write(mgmt_state_path(), json);
    }
}

fn clear_mgmt_state_files() {
    let _ = fs::remove_file(mgmt_state_path());
    let _ = fs::remove_file(mgmt_pw_path());
}

/// If a previous Nightfeed Rust instance crashed or updated without stopping its OpenVPN,
/// cleanly shut it down via the persisted management port before launching a new tunnel.
fn cleanup_previous_managed_openvpn() {
    let path = mgmt_state_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let _ = fs::remove_file(&path);
    if let Ok(st) = serde_json::from_str::<PersistedMgmt>(&raw) {
        stop_openvpn_gracefully(Some((st.port, st.password)), st.pid);
    }
}

fn cleanup_old_session_logs(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with("ovpn-rust-") && name.ends_with(".log") {
            let _ = fs::remove_file(ent.path());
        }
    }
}

/// Mirrors Electron's `scheduleSplitTunnelFix`: re-applies the split-tunnel routing after
/// OpenVPN finishes adding routes, then verifies the VPN adapter really has a default route
/// (required for VPN-bound torrent sockets). Registers the elevated task once if needed.
async fn split_tunnel_watchdog(
    inner: Arc<Mutex<VpnInner>>,
    gen: u64,
    ip: String,
    if_idx: u32,
    log_p: PathBuf,
) {
    let same_gen = |inner: &Arc<Mutex<VpnInner>>| inner.lock().unwrap().generation == gen;

    // Upgrade legacy console-flashing powershell.exe task to windowless wscript.exe once.
    if tokio::task::spawn_blocking(split_task_uses_console).await.unwrap_or(false) {
        append_log("vpn", "Upgrading NightfeedSplitTunnel task to silent mode (one-time UAC prompt)");
        let _ = tokio::task::spawn_blocking(register_split_task_elevated).await;
    }

    for secs in [1u64, 2, 5] {
        tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
        if !same_gen(&inner) {
            return;
        }
        // Skip redundant task runs once route, metric, and LAN WeakHostSend are already set
        // (and no stale duplicate/persistent 0.0.0.0/0 routes exist on the VPN adapter).
        let gw_now = parse_gateway_from_log(&fs::read_to_string(&log_p).unwrap_or_default());
        let gw_check = gw_now.clone();
        if tokio::task::spawn_blocking(move || split_tunnel_already_ok(if_idx, gw_check.as_deref()))
            .await
            .unwrap_or(false)
        {
            continue;
        }
        let ip2 = ip.clone();
        let _ = tokio::task::spawn_blocking(move || {
            apply_windows_split_tunnel(&ip2, gw_now.as_deref());
        })
        .await;
    }
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    if !same_gen(&inner) {
        return;
    }

    let mut route = tokio::task::spawn_blocking(move || vpn_default_route(if_idx))
        .await
        .ok()
        .flatten();
    if route.is_none() {
        let has_task = tokio::task::spawn_blocking(split_task_exists).await.unwrap_or(true);
        if !has_task {
            append_log(
                "vpn",
                "VPN adapter has no default route — registering NightfeedSplitTunnel task (one-time UAC prompt)",
            );
            let ip2 = ip.clone();
            let log2 = log_p.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let gw = parse_gateway_from_log(&fs::read_to_string(&log2).unwrap_or_default());
                apply_windows_split_tunnel(&ip2, gw.as_deref());
                register_split_task_elevated();
            })
            .await;
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            route = tokio::task::spawn_blocking(move || vpn_default_route(if_idx))
                .await
                .ok()
                .flatten();
        }
    }

    let log_txt = fs::read_to_string(&log_p).unwrap_or_default();
    match &route {
        Some(r) => append_log(
            "vpn",
            &format!("VPN adapter (if {}) default route OK: via {} — torrents can reach peers", if_idx, r),
        ),
        None => {
            append_log(
                "vpn",
                &format!(
                    "VPN adapter (if {}) has NO default route — VPN-bound torrents cannot reach peers. gateway-from-log={:?}",
                    if_idx,
                    parse_gateway_from_log(&log_txt)
                ),
            );
            for l in openvpn_route_lines(&log_txt) {
                append_log("vpn", &format!("ovpn: {}", l));
            }
        }
    }
    let mut g = inner.lock().unwrap();
    if g.generation == gen && g.status.state == VpnConnectionState::Connected {
        if route.is_none() {
            g.status.last_error = Some(
                "VPN adapter has no internet route — torrents can't reach peers (approve the UAC prompt or reconnect VPN)".into(),
            );
            g.status.message = format!("{} · no torrent route", g.status.message.trim_end_matches(" · no torrent route"));
        }
    }
}

#[derive(Clone)]
pub struct VpnManager {
    inner: Arc<Mutex<VpnInner>>,
    rt: Handle,
}

struct VpnInner {
    status: VpnStatus,
    pid: Option<u32>,
    mgmt: Option<(u16, String)>,
    log_path: Option<PathBuf>,
    generation: u64,
    /// Bumped whenever the VPN connects, soft-reconnects (`ping-restart`), changes IP, or
    /// refreshes its split-tunnel route so `TorrentEngine` rebuilds stale bound sockets.
    reconnect_epoch: u64,
    last_recovery_at: Option<std::time::Instant>,
}

impl VpnManager {
    pub fn new(rt: Handle, settings: &AppSettings) -> Self {
        let ovpn = detect_openvpn();
        let ovpn_ver = ovpn.as_deref().and_then(detect_openvpn_version);
        let cfg = resolve_config_path(settings);
        let mut st = VpnStatus {
            enabled: settings.vpn_enabled,
            state: VpnConnectionState::Disconnected,
            message: "Disconnected".into(),
            openvpn_found: ovpn.is_some(),
            openvpn_path: ovpn,
            openvpn_version: ovpn_ver,
            config_path: cfg.as_ref().map(|p| p.to_string_lossy().to_string()),
            config_name: if settings.vpn_config_name.is_empty() {
                cfg.as_ref()
                    .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(|s| s.to_string()))
            } else {
                Some(settings.vpn_config_name.clone())
            },
            bind_address: None,
            bind_if_index: None,
            bind_device_name: None,
            require_for_torrents: settings.vpn_require_for_torrents,
            kill_switch: settings.vpn_enabled && settings.vpn_require_for_torrents,
            last_error: None,
        };
        if st.kill_switch {
            st.message = "Kill switch active — connect VPN to allow torrents".into();
        }
        Self {
            inner: Arc::new(Mutex::new(VpnInner {
                status: st,
                pid: None,
                mgmt: None,
                log_path: None,
                generation: 0,
                reconnect_epoch: 0,
                last_recovery_at: None,
            })),
            rt,
        }
    }

    pub fn sync_settings(&self, settings: &AppSettings) {
        let mut g = self.inner.lock().unwrap();
        let cfg = resolve_config_path(settings);
        g.status.enabled = settings.vpn_enabled;
        g.status.require_for_torrents = settings.vpn_require_for_torrents;
        g.status.config_path = cfg.as_ref().map(|p| p.to_string_lossy().to_string());
        if !settings.vpn_config_name.is_empty() {
            g.status.config_name = Some(settings.vpn_config_name.clone());
        }
        g.status.kill_switch = settings.vpn_enabled
            && settings.vpn_require_for_torrents
            && g.status.state != VpnConnectionState::Connected;
    }

    pub fn status(&self) -> VpnStatus {
        self.inner.lock().unwrap().status.clone()
    }

    pub fn reconnect_epoch(&self) -> u64 {
        self.inner.lock().unwrap().reconnect_epoch
    }

    /// Called when live torrent VPN egress fails on a supposedly-connected tunnel:
    /// 1. Re-checks the live TAP adapter IP & split-tunnel default route (fixing route loss or
    ///    IP drift after an OpenVPN `ping-restart` / network hiccup).
    /// 2. Re-probes VPN egress; if the tunnel itself is wedged, sends `SIGUSR1` to OpenVPN's
    ///    local management port so OpenVPN cleanly re-establishes the tunnel in ~3 seconds
    ///    with zero UAC prompts.
    pub fn recover_stale_tunnel(&self, reason: &str) {
        let (gen, ip_opt, dev_opt, if_opt, log_opt, mgmt_opt) = {
            let mut g = self.inner.lock().unwrap();
            if g.status.state != VpnConnectionState::Connected {
                return;
            }
            if let Some(last) = g.last_recovery_at {
                if last.elapsed().as_secs() < 45 {
                    return;
                }
            }
            g.last_recovery_at = Some(std::time::Instant::now());
            (
                g.generation,
                g.status.bind_address.clone(),
                g.status.bind_device_name.clone(),
                g.status.bind_if_index,
                g.log_path.clone(),
                g.mgmt.clone(),
            )
        };

        let inner = self.inner.clone();
        let reason_s = reason.to_string();
        self.rt.spawn(async move {
            append_log("vpn", &format!("Starting VPN tunnel recovery ({})", reason_s));

            let log_txt = log_opt
                .as_ref()
                .and_then(|p| fs::read_to_string(p).ok())
                .unwrap_or_default();
            let log_ip = parse_ip_from_log(&log_txt);
            let log_gw = parse_gateway_from_log(&log_txt);

            let live_ip = {
                let dev_c = dev_opt.clone();
                tokio::task::spawn_blocking(move || live_adapter_ipv4(dev_c.as_deref(), if_opt))
                    .await
                    .ok()
                    .flatten()
            };

            let target_ip = live_ip
                .or(log_ip)
                .or(ip_opt.clone());

            if let Some(ip_str) = target_ip {
                let ip_c = ip_str.clone();
                let gw_c = log_gw.clone();
                let (new_idx, new_dev, route_ok_before) = tokio::task::spawn_blocking(move || {
                    let (idx, dev) = windows_adapter_for_ip(&ip_c);
                    let ok_before = idx
                        .map(|i| split_tunnel_already_ok(i, gw_c.as_deref()))
                        .unwrap_or(false);
                    if !ok_before {
                        apply_windows_split_tunnel(&ip_c, gw_c.as_deref());
                    }
                    (idx, dev, ok_before)
                })
                .await
                .unwrap_or((if_opt, dev_opt.clone(), false));

                let ip_changed = ip_opt.as_deref() != Some(ip_str.as_str());
                if !route_ok_before || ip_changed {
                    append_log(
                        "vpn",
                        &format!(
                            "VPN recovery: re-applied split-tunnel route for {} (if {:?}, ip_changed={}, route_was_ok={})",
                            ip_str, new_idx, ip_changed, route_ok_before
                        ),
                    );
                    {
                        let mut g = inner.lock().unwrap();
                        if g.generation != gen {
                            return;
                        }
                        g.status.bind_address = Some(ip_str.clone());
                        if new_idx.is_some() {
                            g.status.bind_if_index = new_idx;
                        }
                        if new_dev.is_some() {
                            g.status.bind_device_name = new_dev.clone();
                        }
                        g.status.last_error = None;
                        g.status.message = match &g.status.bind_device_name {
                            Some(d) => format!("Connected — {} ({})", ip_str, d),
                            None => format!("Connected — {}", ip_str),
                        };
                        g.reconnect_epoch = g.reconnect_epoch.wrapping_add(1);
                    }
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }

                // Verify whether egress is now working on the refreshed route/IP
                match crate::torrent_engine::probe_bound_egress(&ip_str).await {
                    Ok(pub_ip) => {
                        append_log(
                            "vpn",
                            &format!("VPN recovery succeeded — egress healthy via {}: {}", ip_str, pub_ip),
                        );
                        let mut g = inner.lock().unwrap();
                        if g.generation == gen {
                            g.status.last_error = None;
                            g.reconnect_epoch = g.reconnect_epoch.wrapping_add(1);
                        }
                        return;
                    }
                    Err(e) => {
                        append_log(
                            "vpn",
                            &format!("VPN recovery: egress still unreachable via {} ({})", ip_str, e),
                        );
                    }
                }
            }

            // Tunnel is wedged even with valid local routing — trigger clean OpenVPN soft-restart
            // via management port `SIGUSR1` (re-handshakes in ~3s without restarting the process).
            if let Some((port, pw)) = mgmt_opt {
                let sent = tokio::task::spawn_blocking(move || send_management_sigusr1(port, &pw))
                    .await
                    .unwrap_or(false);
                if sent {
                    append_log(
                        "vpn",
                        &format!(
                            "VPN recovery: sent SIGUSR1 to OpenVPN management port {} — awaiting fresh tunnel",
                            port
                        ),
                    );
                } else {
                    append_log(
                        "vpn",
                        &format!(
                            "VPN recovery: could not reach OpenVPN management port {}",
                            port
                        ),
                    );
                }
            }
        });
    }

    pub fn kill_switch_active(&self) -> bool {
        let g = self.inner.lock().unwrap();
        g.status.enabled
            && g.status.require_for_torrents
            && g.status.state != VpnConnectionState::Connected
    }

    pub fn connect(&self, settings: AppSettings) {
        let inner = self.inner.clone();
        self.rt.spawn(async move {
            let (gen, prev_pid, prev_mgmt) = {
                let mut g = inner.lock().unwrap();
                let prev_pid = g.pid.take();
                let prev_mgmt = g.mgmt.take();
                g.generation += 1;
                g.status.state = VpnConnectionState::Connecting;
                g.status.message = "Starting OpenVPN (split tunnel)…".into();
                g.status.last_error = None;
                g.status.bind_address = None;
                g.status.bind_if_index = None;
                g.status.bind_device_name = None;
                g.status.kill_switch = settings.vpn_enabled && settings.vpn_require_for_torrents;
                (g.generation, prev_pid, prev_mgmt)
            };

            // Gracefully terminate any previous Rust-managed OpenVPN (works even for SYSTEM
            // Interactive Service processes via management SIGTERM).
            let _ = tokio::task::spawn_blocking(move || {
                if prev_pid.is_some() || prev_mgmt.is_some() {
                    stop_openvpn_gracefully(prev_mgmt, prev_pid);
                }
                cleanup_previous_managed_openvpn();
            })
            .await;

            let exe = match detect_openvpn() {
                Some(p) => p,
                None => {
                    let mut g = inner.lock().unwrap();
                    if g.generation == gen {
                        g.status.state = VpnConnectionState::Error;
                        g.status.openvpn_found = false;
                        g.status.last_error = Some("openvpn.exe not found (install OpenVPN Community)".into());
                        g.status.message = "OpenVPN not installed".into();
                    }
                    return;
                }
            };

            let cfg_path = match resolve_config_path(&settings) {
                Some(p) => p,
                None => {
                    let mut g = inner.lock().unwrap();
                    if g.generation == gen {
                        g.status.state = VpnConnectionState::Error;
                        g.status.last_error = Some("No .ovpn profile imported".into());
                        g.status.message = "Import an .ovpn profile in Settings".into();
                    }
                    return;
                }
            };

            let dir = vpn_dir();
            let _ = fs::create_dir_all(&dir);
            cleanup_old_session_logs(&dir);
            if cfg_path == stored_config_path() {
                if let Ok(raw) = fs::read_to_string(&cfg_path) {
                    let sanitized = sanitize_ovpn_for_split_tunnel(&raw);
                    if sanitized != raw {
                        let _ = fs::write(&cfg_path, sanitized);
                    }
                }
            }

            // Use a fresh per-session log file so a locked/stale ovpn.log from any leftover
            // OpenVPN process can NEVER be misread as the active connection.
            let ts_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let log_name = format!("ovpn-rust-{}-{}.log", ts_ms, gen);
            let log_p = dir.join(&log_name);
            let _ = fs::write(&log_p, "");

            let mgmt_port = pick_free_local_port();
            let mgmt_pw = generate_mgmt_password();
            let mgmt_pw_file = mgmt_pw_path();
            let _ = fs::write(&mgmt_pw_file, format!("{}\n", mgmt_pw));

            let cfg_arg = if cfg_path.parent() == Some(dir.as_path()) {
                cfg_path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| cfg_path.to_string_lossy().to_string())
            } else {
                cfg_path.to_string_lossy().to_string()
            };

            // Match Electron's proven split-tunnel flags + local TCP management interface:
            // ignore full-tunnel redirect/DNS, keep route-gateway & install a high-metric default
            // route on TAP so VPN-bound torrent sockets reach peers while LAN stays default.
            let mut args: Vec<String> = vec![
                "--cd".into(),
                dir.to_string_lossy().to_string(),
                "--config".into(),
                cfg_arg,
                "--log".into(),
                log_name,
                "--management".into(),
                "127.0.0.1".into(),
                mgmt_port.to_string(),
                "mgmt-rust.pw".into(),
                "--route-metric".into(),
                "999".into(),
                "--route-delay".into(),
                "2".into(),
                "--pull-filter".into(),
                "ignore".into(),
                "redirect-gateway".into(),
                "--pull-filter".into(),
                "ignore".into(),
                "redirect-gateway-ipv6".into(),
                "--pull-filter".into(),
                "ignore".into(),
                "route 0.0.0.0".into(),
                "--pull-filter".into(),
                "ignore".into(),
                "route 128.0.0.0".into(),
                "--pull-filter".into(),
                "ignore".into(),
                "route-ipv6".into(),
                "--pull-filter".into(),
                "ignore".into(),
                "block-outside-dns".into(),
                "--pull-filter".into(),
                "ignore".into(),
                "dhcp-option DNS".into(),
                "--pull-filter".into(),
                "ignore".into(),
                "dhcp-option DNS6".into(),
                "--route".into(),
                "0.0.0.0".into(),
                "0.0.0.0".into(),
                "vpn_gateway".into(),
                "999".into(),
                "--verb".into(),
                "3".into(),
            ];
            if !settings.vpn_username.trim().is_empty() && !settings.vpn_password.is_empty() {
                let auth_p = auth_file_path();
                let _ = fs::write(
                    &auth_p,
                    format!("{}\n{}\n", settings.vpn_username.trim(), settings.vpn_password),
                );
                args.push("--auth-user-pass".into());
                args.push("auth-user-pass.txt".into());
            }

            let opt_line = args
                .iter()
                .map(|a| {
                    if a.contains(' ') {
                        format!("\"{}\"", a)
                    } else {
                        a.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            let cwd = dir.to_string_lossy().to_string();

            let launch = tokio::task::spawn_blocking(move || {
                start_via_interactive_service(&cwd, &opt_line)
                    .or_else(|_| start_elevated(&exe, &args, &dir))
            })
            .await;

            let pid = match launch {
                Ok(Ok(pid)) => pid,
                Ok(Err(e)) => {
                    let mut g = inner.lock().unwrap();
                    if g.generation == gen {
                        g.status.state = VpnConnectionState::Error;
                        g.status.last_error = Some(e.to_string());
                        g.status.message = format!("VPN start failed: {}", e);
                    }
                    return;
                }
                Err(e) => {
                    let mut g = inner.lock().unwrap();
                    if g.generation == gen {
                        g.status.state = VpnConnectionState::Error;
                        g.status.last_error = Some(e.to_string());
                        g.status.message = "VPN start task failed".into();
                    }
                    return;
                }
            };

            let stale = {
                let mut g = inner.lock().unwrap();
                if g.generation != gen {
                    true
                } else {
                    g.pid = Some(pid);
                    g.mgmt = Some((mgmt_port, mgmt_pw.clone()));
                    false
                }
            };
            if stale {
                let pw_c = mgmt_pw.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    stop_openvpn_gracefully(Some((mgmt_port, pw_c)), Some(pid));
                })
                .await;
                return;
            }
            save_mgmt_state(mgmt_port, &mgmt_pw, Some(pid));
            append_log("vpn", &format!("OpenVPN started (PID {}, mgmt 127.0.0.1:{})", pid, mgmt_port));

            // Poll ovpn.log for up to 45s until connected, then monitor liveness + soft-reconnects.
            let started = std::time::Instant::now();
            let mut connected_events: usize = 0;
            let mut active_ip: Option<String> = None;
            let mut active_gw: Option<String> = None;
            let mut active_dev_name: Option<String> = None;
            let mut active_if_idx: Option<u32> = None;
            let mut last_ip_refresh: Option<(String, std::time::Instant)> = None;
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(750)).await;
                let (still_same, current_state) = {
                    let g = inner.lock().unwrap();
                    (g.generation == gen, g.status.state.clone())
                };
                if !still_same {
                    return;
                }
                let log_txt = fs::read_to_string(&log_p).unwrap_or_default();
                if log_txt.contains("AUTH_FAILED") {
                    let mut g = inner.lock().unwrap();
                    if g.generation == gen {
                        g.status.state = VpnConnectionState::Error;
                        g.status.last_error = Some("VPN authentication failed".into());
                        g.status.message = "Authentication failed (check VPN username/password)".into();
                        g.status.kill_switch = g.status.enabled && g.status.require_for_torrents;
                    }
                    return;
                }

                if current_state == VpnConnectionState::Connecting {
                    if log_indicates_connected(&log_txt) {
                        let _ = fs::write(ovpn_log_path(), &log_txt);
                        let ip = parse_ip_from_log(&log_txt);
                        let gw = parse_gateway_from_log(&log_txt);
                        let (if_idx, dev_name, ovpn_count) = if let Some(ref ip_str) = ip {
                            let ip_clone = ip_str.clone();
                            let gw_clone = gw.clone();
                            tokio::task::spawn_blocking(move || {
                                apply_windows_split_tunnel(&ip_clone, gw_clone.as_deref());
                                let (idx, name) = windows_adapter_for_ip(&ip_clone);
                                (idx, name, count_openvpn_processes())
                            })
                            .await
                            .unwrap_or((None, None, 1))
                        } else {
                            (None, None, 1)
                        };
                        if ovpn_count > 1 {
                            append_log(
                                "vpn",
                                &format!(
                                    "Warning: {} openvpn.exe processes running (leftover processes from earlier runs may hold extra TAP adapters)",
                                    ovpn_count
                                ),
                            );
                        }
                        connected_events = count_connected_events(&log_txt).max(1);
                        active_ip = ip.clone();
                        active_gw = gw.clone();
                        active_dev_name = dev_name.clone();
                        active_if_idx = if_idx;
                        let mut g = inner.lock().unwrap();
                        if g.generation == gen {
                            g.log_path = Some(log_p.clone());
                            g.reconnect_epoch = g.reconnect_epoch.wrapping_add(1);
                            g.status.state = VpnConnectionState::Connected;
                            g.status.bind_address = ip.clone();
                            g.status.bind_if_index = if_idx;
                            g.status.bind_device_name = dev_name.clone();
                            g.status.kill_switch = false;
                            g.status.last_error = None;
                            g.status.message = match (&ip, &dev_name) {
                                (Some(a), Some(d)) => format!("Connected — {} ({})", a, d),
                                (Some(a), None) => format!("Connected — {}", a),
                                _ => "Connected".into(),
                            };
                            append_log("vpn", &g.status.message);
                            drop(g);
                            if let (Some(ip_s), Some(idx)) = (ip.clone(), if_idx) {
                                let inner2 = inner.clone();
                                let log_p2 = log_p.clone();
                                tokio::spawn(split_tunnel_watchdog(inner2, gen, ip_s, idx, log_p2));
                            }
                        }
                    } else if started.elapsed().as_secs() > 45 {
                        let mut g = inner.lock().unwrap();
                        if g.generation == gen {
                            g.status.state = VpnConnectionState::Error;
                            g.status.last_error = Some("Timed out waiting for OpenVPN handshake".into());
                            g.status.message = "Connection timed out — check ovpn.log".into();
                        }
                        return;
                    }
                } else if current_state == VpnConnectionState::Connected {
                    let alive = tokio::task::spawn_blocking(move || is_pid_alive(pid))
                        .await
                        .unwrap_or(true);
                    if !alive {
                        let mut g = inner.lock().unwrap();
                        if g.generation == gen {
                            g.pid = None;
                            g.status.state = VpnConnectionState::Disconnected;
                            g.status.bind_address = None;
                            g.status.bind_if_index = None;
                            g.status.bind_device_name = None;
                            g.status.kill_switch = g.status.enabled && g.status.require_for_torrents;
                            g.status.message = if g.status.kill_switch {
                                "VPN dropped — kill switch engaged".into()
                            } else {
                                "OpenVPN exited".into()
                            };
                            append_log("vpn", &g.status.message);
                        }
                        return;
                    }

                    // Detect OpenVPN internal soft-reconnects (`ping-restart` / `SIGUSR1`) and
                    // live TAP IPv4 drift: the OpenVPN PID stays alive, but the TAP IP and/or
                    // ActiveStore 0.0.0.0/0 route get reset, breaking any existing bound torrent
                    // session until we refresh split-tunnel routing and bump `reconnect_epoch`.
                    let cur_events = count_connected_events(&log_txt);
                    let log_ip = parse_ip_from_log(&log_txt);
                    let log_gw = parse_gateway_from_log(&log_txt);
                    let live_ip = {
                        let dev_c = active_dev_name.clone();
                        let idx_c = active_if_idx;
                        let cur_ip_c = active_ip.clone();
                        tokio::task::spawn_blocking(move || {
                            if let Some(ref ip_s) = cur_ip_c {
                                if ip_is_live_on_any_adapter(ip_s) {
                                    return Some(ip_s.clone());
                                }
                            }
                            live_adapter_ipv4(dev_c.as_deref(), idx_c)
                        })
                        .await
                        .ok()
                        .flatten()
                    };

                    let effective_ip = live_ip
                        .as_ref()
                        .filter(|lip| Some(lip.as_str()) != active_ip.as_deref())
                        .cloned()
                        .or_else(|| log_ip.clone())
                        .or_else(|| live_ip.clone());

                    let soft_reconnected = cur_events > connected_events;
                    let ip_changed = effective_ip.is_some() && effective_ip != active_ip;
                    let gw_changed = log_gw.is_some() && log_gw != active_gw;

                    if soft_reconnected || ip_changed || gw_changed {
                        let _ = fs::write(ovpn_log_path(), &log_txt);
                        if let Some(new_ip) = effective_ip.clone() {
                            // OpenVPN often updates the TAP DHCP IP a few seconds BEFORE it
                            // logs `Initialization Sequence Completed`. Skip a duplicate session
                            // reset when the log event arrives right after an IP-change refresh
                            // for the exact same IP.
                            let duplicate_same_ip_event = !ip_changed
                                && !gw_changed
                                && last_ip_refresh.as_ref().map_or(false, |(lip, at)| {
                                    lip == &new_ip && at.elapsed().as_secs() < 25
                                });
                            if duplicate_same_ip_event {
                                connected_events = cur_events.max(connected_events);
                                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                                continue;
                            }

                            if ip_changed {
                                append_log(
                                    "vpn",
                                    &format!(
                                        "OpenVPN soft-reconnected: IP changed {} -> {} (gw={:?}) — refreshing split-tunnel route",
                                        active_ip.as_deref().unwrap_or("none"),
                                        new_ip,
                                        log_gw
                                    ),
                                );
                            } else {
                                append_log(
                                    "vpn",
                                    &format!(
                                        "OpenVPN soft-reconnected (ping-restart) on {} (gw={:?}) — re-verifying split-tunnel route",
                                        new_ip,
                                        log_gw
                                    ),
                                );
                            }

                            let ip_clone = new_ip.clone();
                            let gw_clone = log_gw.clone();
                            let (new_idx, new_dev) = tokio::task::spawn_blocking(move || {
                                apply_windows_split_tunnel(&ip_clone, gw_clone.as_deref());
                                windows_adapter_for_ip(&ip_clone)
                            })
                            .await
                            .unwrap_or((active_if_idx, active_dev_name.clone()));

                            connected_events = cur_events.max(connected_events);
                            active_ip = Some(new_ip.clone());
                            last_ip_refresh = Some((new_ip.clone(), std::time::Instant::now()));
                            if log_gw.is_some() {
                                active_gw = log_gw.clone();
                            }
                            if new_idx.is_some() {
                                active_if_idx = new_idx;
                            }
                            if new_dev.is_some() {
                                active_dev_name = new_dev.clone();
                            }

                            let mut g = inner.lock().unwrap();
                            if g.generation == gen {
                                g.reconnect_epoch = g.reconnect_epoch.wrapping_add(1);
                                g.status.bind_address = Some(new_ip.clone());
                                g.status.bind_if_index = active_if_idx;
                                g.status.bind_device_name = active_dev_name.clone();
                                g.status.last_error = None;
                                g.status.message = match &active_dev_name {
                                    Some(d) => format!("Connected — {} ({})", new_ip, d),
                                    None => format!("Connected — {}", new_ip),
                                };
                                drop(g);
                                if let Some(idx) = active_if_idx {
                                    let inner2 = inner.clone();
                                    let log_p2 = log_p.clone();
                                    tokio::spawn(split_tunnel_watchdog(
                                        inner2, gen, new_ip, idx, log_p2,
                                    ));
                                }
                            }
                        } else {
                            connected_events = cur_events.max(connected_events);
                        }
                    }

                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                } else {
                    return;
                }
            }
        });
    }

    pub fn refresh_openvpn_installation(&self) {
        let ovpn = detect_openvpn();
        let ver = ovpn.as_deref().and_then(detect_openvpn_version);
        let mut g = self.inner.lock().unwrap();
        g.status.openvpn_found = ovpn.is_some();
        g.status.openvpn_path = ovpn;
        g.status.openvpn_version = ver;
    }

    /// Non-blocking disconnect for UI buttons (runs SIGTERM + wait off the UI thread).
    pub fn disconnect_async(&self) {
        let (pid, mgmt) = {
            let mut g = self.inner.lock().unwrap();
            g.generation += 1;
            let pid = g.pid.take();
            let mgmt = g.mgmt.take();
            g.status.state = VpnConnectionState::Disconnected;
            g.status.bind_address = None;
            g.status.bind_if_index = None;
            g.status.bind_device_name = None;
            g.status.kill_switch = g.status.enabled && g.status.require_for_torrents;
            g.status.message = if g.status.kill_switch {
                "Disconnected (kill switch active)".into()
            } else {
                "Disconnected".into()
            };
            (pid, mgmt)
        };
        if pid.is_some() || mgmt.is_some() {
            self.rt.spawn_blocking(move || {
                stop_openvpn_gracefully(mgmt, pid);
                clear_mgmt_state_files();
            });
        } else {
            self.rt.spawn_blocking(clear_mgmt_state_files);
        }
    }

    pub fn disconnect(&self) {
        let (pid, mgmt) = {
            let mut g = self.inner.lock().unwrap();
            g.generation += 1;
            let pid = g.pid.take();
            let mgmt = g.mgmt.take();
            g.status.state = VpnConnectionState::Disconnected;
            g.status.bind_address = None;
            g.status.bind_if_index = None;
            g.status.bind_device_name = None;
            g.status.kill_switch = g.status.enabled && g.status.require_for_torrents;
            g.status.message = if g.status.kill_switch {
                "Disconnected (kill switch active)".into()
            } else {
                "Disconnected".into()
            };
            (pid, mgmt)
        };
        if pid.is_some() || mgmt.is_some() {
            stop_openvpn_gracefully(mgmt, pid);
        }
        clear_mgmt_state_files();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openvpn_cli_version_output() {
        let out = "OpenVPN 2.6.12 [git:v2.6.12/038a94bae57a446c] Windows [SSL (OpenSSL)] [LZO]\nlibrary versions: OpenSSL 3.3.1";
        assert_eq!(parse_openvpn_version(out).as_deref(), Some("2.6.12"));
        assert_eq!(
            parse_openvpn_version("OpenVPN 2.7.10 x86_64-w64-mingw32").as_deref(),
            Some("2.7.10")
        );
    }

    #[test]
    fn picks_newest_official_msi_for_arch() {
        let html = r#"
            <a href="https://swupdate.openvpn.org/community/releases/OpenVPN-2.6.14-I001-amd64.msi">old</a>
            <a href="https://swupdate.openvpn.org/community/releases/OpenVPN-2.7.10-I001-amd64.msi">new1</a>
            <a href="https://swupdate.openvpn.org/community/releases/OpenVPN-2.7.10-I002-amd64.msi">new2</a>
            <a href="https://swupdate.openvpn.org/community/releases/OpenVPN-2.7.10-I001-arm64.msi">arm</a>
            <a href="https://evil.example/OpenVPN-9.9.9-I001-amd64.msi">spoof</a>
        "#;
        let latest = parse_latest_openvpn_msi(html, "amd64").unwrap();
        assert_eq!(latest.version, "2.7.10");
        assert_eq!(latest.revision, "I002");
        assert_eq!(
            latest.download_url,
            "https://swupdate.openvpn.org/community/releases/OpenVPN-2.7.10-I002-amd64.msi"
        );
    }

    #[test]
    fn management_sigterm_authenticates_and_sends_signal() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected_pw = "deadbeefcafebabe0123456789abcdef";

        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
            sock.write_all(b"ENTER PASSWORD:").unwrap();
            let mut buf = [0u8; 256];
            let n = sock.read(&mut buf).unwrap();
            let pw_line = String::from_utf8_lossy(&buf[..n]).to_string();
            assert_eq!(pw_line.trim(), expected_pw);
            sock.write_all(b"SUCCESS: password is correct\r\n>INFO:OpenVPN Management Interface\r\n")
                .unwrap();
            let n2 = sock.read(&mut buf).unwrap();
            let cmd = String::from_utf8_lossy(&buf[..n2]).to_string();
            assert_eq!(cmd.trim(), "signal SIGTERM");
            sock.write_all(b"SUCCESS: signal SIGTERM thrown\r\n").unwrap();
        });

        assert!(send_management_sigterm(port, expected_pw));
        srv.join().unwrap();
    }

    #[test]
    fn detects_openvpn_soft_reconnect_and_latest_ip_and_gateway() {
        let log_v1 = "\
2027-01-01 09:30:00 PUSH: Received control message: 'PUSH_REPLY,route-gateway 10.153.192.1,ifconfig 10.153.194.21 255.255.192.0'
2027-01-01 09:30:05 Initialization Sequence Completed
";
        assert_eq!(count_connected_events(log_v1), 1);
        assert_eq!(parse_ip_from_log(log_v1).as_deref(), Some("10.153.194.21"));
        assert_eq!(
            parse_gateway_from_log(log_v1).as_deref(),
            Some("10.153.192.1")
        );

        let log_v2 = format!(
            "{}\
2027-01-01 12:25:30 [Server] Inactivity timeout (--ping-restart), restarting
2027-01-01 12:25:35 PUSH: Received control message: 'PUSH_REPLY,route-gateway 10.84.192.1,ifconfig 10.84.193.77 255.255.192.0'
2027-01-01 12:25:40 Initialization Sequence Completed
",
            log_v1
        );
        assert_eq!(count_connected_events(&log_v2), 2);
        assert_eq!(parse_ip_from_log(&log_v2).as_deref(), Some("10.84.193.77"));
        assert_eq!(
            parse_gateway_from_log(&log_v2).as_deref(),
            Some("10.84.192.1")
        );
    }

    #[test]
    fn management_sigusr1_authenticates_and_sends_soft_restart() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected_pw = "abcdef0123456789abcdef0123456789";

        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
            sock.write_all(b"ENTER PASSWORD:").unwrap();
            let mut buf = [0u8; 256];
            let n = sock.read(&mut buf).unwrap();
            assert_eq!(String::from_utf8_lossy(&buf[..n]).trim(), expected_pw);
            sock.write_all(b"SUCCESS: password is correct\r\n").unwrap();
            let n2 = sock.read(&mut buf).unwrap();
            assert_eq!(String::from_utf8_lossy(&buf[..n2]).trim(), "signal SIGUSR1");
            sock.write_all(b"SUCCESS: signal SIGUSR1 thrown\r\n").unwrap();
        });

        assert!(send_management_sigusr1(port, expected_pw));
        srv.join().unwrap();
    }
}
