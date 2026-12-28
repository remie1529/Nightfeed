use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use socket2::SockRef;

use crate::{Error, bind_device::BindDevice};

#[derive(Clone, Copy, Debug, Default)]
pub struct ConnectOpts<'a> {
    pub source_port: Option<u16>,
    pub bind_device: Option<&'a BindDevice>,
}

pub async fn tcp_connect<'a>(
    addr: SocketAddr,
    opts: ConnectOpts<'a>,
) -> crate::Result<tokio::net::TcpStream> {
    let (sock, bind_addr) = if addr.is_ipv6() {
        (
            tokio::net::TcpSocket::new_v6().map_err(Error::SocketNew)?,
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, opts.source_port.unwrap_or(0))),
        )
    } else {
        (
            tokio::net::TcpSocket::new_v4().map_err(Error::SocketNew)?,
            SocketAddr::from((Ipv4Addr::UNSPECIFIED, opts.source_port.unwrap_or(0))),
        )
    };
    let sref = SockRef::from(&sock);

    #[cfg(not(windows))]
    if let Some(bd) = opts.bind_device {
        bd.bind_sref(&sref, addr.is_ipv6())?;
    }

    #[cfg(windows)]
    let bind_addr = if let Some(bd) = opts.bind_device {
        if !addr.is_ipv6() {
            if let Some(ip4) = bd.ipv4() {
                SocketAddr::from((ip4, opts.source_port.unwrap_or(0)))
            } else {
                bind_addr
            }
        } else if let Some(ip6) = bd.ipv6() {
            SocketAddr::from((ip6, opts.source_port.unwrap_or(0)))
        } else {
            bind_addr
        }
    } else {
        bind_addr
    };

    if bind_addr.port() > 0 || !bind_addr.ip().is_unspecified() {
        #[cfg(not(windows))]
        sref.set_reuse_port(true).map_err(Error::ReusePort)?;
        if bind_addr.port() > 0 {
            sref.set_reuse_address(true).map_err(Error::ReuseAddress)?;
        }
        sref.bind(&bind_addr.into()).map_err(Error::Bind)?;
    }

    // Windows: set IP_UNICAST_IF AFTER bind(), immediately before connect()
    // (matches Electron unicast-if.ts).
    #[cfg(windows)]
    if let Some(bd) = opts.bind_device {
        bd.bind_sref(&sref, addr.is_ipv6())?;
    }

    sock.connect(addr).await.map_err(Error::Connect)
}

/// Diagnostic helper on Windows: connects using ONLY `IP_UNICAST_IF` (no explicit local IP bind).
#[cfg(windows)]
pub async fn tcp_connect_unicast_if_only(
    addr: SocketAddr,
    bd: &BindDevice,
) -> crate::Result<tokio::net::TcpStream> {
    let sock = if addr.is_ipv6() {
        tokio::net::TcpSocket::new_v6().map_err(Error::SocketNew)?
    } else {
        tokio::net::TcpSocket::new_v4().map_err(Error::SocketNew)?
    };
    let sref = SockRef::from(&sock);
    bd.bind_sref(&sref, addr.is_ipv6())?;
    sock.connect(addr).await.map_err(Error::Connect)
}
