//! Pure-Rust async FTP uploader for finished library files.
//! Reads Electron's exact `ftp*` settings. Never logs `ftpPassword`.

use crate::types::AppSettings;
use anyhow::{anyhow, Context, Result};
use std::path::Path;
use std::time::Duration;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const FTP_TIMEOUT: Duration = Duration::from_secs(60);

struct FtpConn {
    reader: BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
}

impl FtpConn {
    async fn connect(host: &str, port: u16) -> Result<Self> {
        let stream = tokio::time::timeout(FTP_TIMEOUT, TcpStream::connect((host, port)))
            .await
            .context("FTP connection timed out")?
            .with_context(|| format!("Failed to connect to FTP {}:{}", host, port))?;
        let (r, w) = stream.into_split();
        let mut conn = Self {
            reader: BufReader::new(r),
            writer: w,
        };
        let (code, msg) = conn.read_response().await?;
        if code != 220 {
            return Err(anyhow!("FTP greeting failed ({}): {}", code, msg));
        }
        Ok(conn)
    }

    async fn read_response(&mut self) -> Result<(u16, String)> {
        let mut first_code: Option<u16> = None;
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(FTP_TIMEOUT, self.reader.read_line(&mut line))
                .await
                .context("FTP response timed out")??;
            if n == 0 {
                return Err(anyhow!("FTP connection closed unexpectedly"));
            }
            let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
            if trimmed.len() >= 3 && trimmed.as_bytes()[0..3].iter().all(|b| b.is_ascii_digit()) {
                let code: u16 = trimmed[0..3].parse().unwrap_or(0);
                let sep = trimmed.as_bytes().get(3).copied().unwrap_or(b' ');
                lines.push(trimmed);
                match first_code {
                    None => {
                        first_code = Some(code);
                        if sep == b' ' {
                            return Ok((code, lines.join("\n")));
                        }
                    }
                    Some(fc) => {
                        if code == fc && sep == b' ' {
                            return Ok((fc, lines.join("\n")));
                        }
                    }
                }
            } else {
                lines.push(trimmed);
            }
        }
    }

    async fn cmd(&mut self, command: &str) -> Result<(u16, String)> {
        tokio::time::timeout(
            FTP_TIMEOUT,
            self.writer
                .write_all(format!("{}\r\n", command).as_bytes()),
        )
        .await
        .context("FTP write timed out")??;
        self.read_response().await
    }

    async fn login(&mut self, user: &str, password: &str) -> Result<()> {
        let (code, msg) = self.cmd(&format!("USER {}", user)).await?;
        if code == 230 {
            return Ok(());
        }
        if code != 331 {
            return Err(anyhow!("FTP USER failed ({}): {}", code, msg));
        }
        // Never include password in error messages
        let (pcode, pmsg) = self.cmd(&format!("PASS {}", password)).await?;
        if pcode != 230 {
            return Err(anyhow!("FTP authentication failed ({}): {}", pcode, pmsg));
        }
        Ok(())
    }

    async fn ensure_dir(&mut self, remote_base: &str) -> Result<()> {
        let clean = normalize_remote_base(remote_base);
        if clean.is_empty() {
            return Ok(());
        }
        if clean.starts_with('/') {
            let _ = self.cmd("CWD /").await;
        }
        for seg in clean.split('/').filter(|s| !s.is_empty()) {
            let (code, _) = self.cmd(&format!("CWD {}", seg)).await?;
            if code != 250 {
                let _ = self.cmd(&format!("MKD {}", seg)).await?;
                let (c2, m2) = self.cmd(&format!("CWD {}", seg)).await?;
                if c2 != 250 {
                    return Err(anyhow!("FTP could not enter directory '{}': {}", seg, m2));
                }
            }
        }
        Ok(())
    }

    async fn open_passive(&mut self, host: &str) -> Result<TcpStream> {
        // Try EPSV first (works over IPv4 & IPv6 + NAT), fall back to PASV
        if let Ok((229, msg)) = self.cmd("EPSV").await {
            if let Some(port) = parse_epsv_port(&msg) {
                return tokio::time::timeout(FTP_TIMEOUT, TcpStream::connect((host, port)))
                    .await
                    .context("FTP EPSV data connection timed out")?
                    .with_context(|| format!("FTP EPSV data connect {}:{} failed", host, port));
            }
        }
        let (code, msg) = self.cmd("PASV").await?;
        if code != 227 {
            return Err(anyhow!("FTP PASV failed ({}): {}", code, msg));
        }
        let (pasv_ip, pasv_port) =
            parse_pasv_addr(&msg).ok_or_else(|| anyhow!("Could not parse FTP PASV response"))?;
        let connect_host = if pasv_ip == "0.0.0.0" {
            host.to_string()
        } else {
            pasv_ip
        };
        tokio::time::timeout(FTP_TIMEOUT, TcpStream::connect((connect_host.as_str(), pasv_port)))
            .await
            .context("FTP PASV data connection timed out")?
            .with_context(|| format!("FTP data connect {}:{} failed", connect_host, pasv_port))
    }

    async fn quit(mut self) {
        let _ = self.cmd("QUIT").await;
    }
}

pub fn normalize_remote_base(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string()
}

pub fn parse_epsv_port(resp: &str) -> Option<u16> {
    let start = resp.find('(')?;
    let end = resp[start + 1..].find(')')? + start + 1;
    let inner = &resp[start + 1..end];
    let delim = inner.chars().next()?;
    let parts: Vec<&str> = inner.split(delim).collect();
    // format: |||port|
    parts.get(3)?.parse::<u16>().ok()
}

pub fn parse_pasv_addr(resp: &str) -> Option<(String, u16)> {
    let start = resp.find('(')?;
    let end = resp[start + 1..].find(')')? + start + 1;
    let nums: Vec<u16> = resp[start + 1..end]
        .split(',')
        .filter_map(|s| s.trim().parse::<u16>().ok())
        .collect();
    if nums.len() != 6 {
        return None;
    }
    let ip = format!("{}.{}.{}.{}", nums[0], nums[1], nums[2], nums[3]);
    let port = nums[4] * 256 + nums[5];
    Some((ip, port))
}

pub async fn test_connection(settings: &AppSettings) -> Result<String> {
    let host = settings.ftp_host.trim();
    if host.is_empty() {
        return Err(anyhow!("FTP host is not set"));
    }
    let port = if settings.ftp_port > 0 {
        settings.ftp_port
    } else {
        21
    };
    let user = if settings.ftp_user.trim().is_empty() {
        "anonymous"
    } else {
        settings.ftp_user.trim()
    };
    let mut conn = FtpConn::connect(host, port).await?;
    conn.login(user, &settings.ftp_password).await?;
    if !settings.ftp_remote_base_path.trim().is_empty() {
        conn.ensure_dir(&settings.ftp_remote_base_path).await?;
    }
    let (_, pwd) = conn.cmd("PWD").await.unwrap_or((257, String::new()));
    conn.quit().await;
    Ok(format!("FTP OK ({}:{}) {}", host, port, pwd))
}

pub async fn upload_finished_file(settings: &AppSettings, local_path: &str) -> Result<String> {
    if !settings.ftp_enabled {
        return Ok(String::new());
    }
    let host = settings.ftp_host.trim();
    if host.is_empty() {
        return Err(anyhow!("FTP host is not set"));
    }
    let local = Path::new(local_path.trim());
    let file_name = local
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("Invalid local file path for FTP upload"))?;
    let port = if settings.ftp_port > 0 {
        settings.ftp_port
    } else {
        21
    };
    let user = if settings.ftp_user.trim().is_empty() {
        "anonymous"
    } else {
        settings.ftp_user.trim()
    };

    let mut conn = FtpConn::connect(host, port).await?;
    conn.login(user, &settings.ftp_password).await?;
    let (tcode, tmsg) = conn.cmd("TYPE I").await?;
    if tcode != 200 {
        return Err(anyhow!("FTP TYPE I failed ({}): {}", tcode, tmsg));
    }
    conn.ensure_dir(&settings.ftp_remote_base_path).await?;
    let mut data_stream = conn.open_passive(host).await?;

    let (scode, smsg) = conn.cmd(&format!("STOR {}", file_name)).await?;
    if scode != 150 && scode != 125 {
        return Err(anyhow!("FTP STOR failed ({}): {}", scode, smsg));
    }

    let mut f = File::open(local)
        .await
        .with_context(|| format!("Failed to open {} for FTP upload", local.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut sent: u64 = 0;
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        tokio::time::timeout(FTP_TIMEOUT, data_stream.write_all(&buf[..n]))
            .await
            .context("FTP data upload timed out")??;
        sent += n as u64;
    }
    data_stream.shutdown().await?;
    drop(data_stream);

    let (done_code, done_msg) = conn.read_response().await?;
    conn.quit().await;
    if done_code != 226 && done_code != 250 {
        return Err(anyhow!(
            "FTP transfer did not complete cleanly ({}): {}",
            done_code,
            done_msg
        ));
    }

    let base = normalize_remote_base(&settings.ftp_remote_base_path);
    let remote = if base.is_empty() {
        file_name.to_string()
    } else {
        format!("{}/{}", base, file_name)
    };
    Ok(format!("Uploaded {} ({} MB) to {}", file_name, sent / (1024 * 1024), remote))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pasv_and_epsv_responses() {
        let (ip, port) =
            parse_pasv_addr("227 Entering Passive Mode (192,168,1,50,195,80).").unwrap();
        assert_eq!(ip, "192.168.1.50");
        assert_eq!(port, 195 * 256 + 80);

        let eport = parse_epsv_port("229 Entering Extended Passive Mode (|||50000|)").unwrap();
        assert_eq!(eport, 50000);
        assert_eq!(normalize_remote_base(r"\media\tv\"), "/media/tv");
    }
}
