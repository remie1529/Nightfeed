#[cfg(test)]
pub(crate) mod tests;

use crate::Error;
use std::{
    ffi::CString,
    net::{Ipv4Addr, Ipv6Addr},
    num::NonZeroU32,
    str::FromStr,
};

#[cfg(windows)]
#[link(name = "ws2_32")]
unsafe extern "system" {
    fn setsockopt(
        s: usize,
        level: i32,
        optname: i32,
        optval: *const u8,
        optlen: i32,
    ) -> i32;
}

#[derive(Debug, Clone)]
pub struct BindDevice {
    #[allow(unused)]
    index: NonZeroU32,
    #[allow(unused)]
    name: CString,
    #[cfg(windows)]
    ipv4: Option<Ipv4Addr>,
    #[cfg(windows)]
    ipv6: Option<Ipv6Addr>,
}

impl BindDevice {
    #[cfg(not(windows))]
    pub fn new_from_name(name: &str) -> crate::Result<Self> {
        let name = CString::new(name).map_err(|_| Error::BindDeviceInvalid)?;

        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        let index = NonZeroU32::new(index)
            .ok_or_else(|| Error::BindDeviceInvalidError(std::io::Error::last_os_error()))?;
        Ok(Self { index, name })
    }

    #[cfg(windows)]
    pub fn new_from_name(name: &str) -> crate::Result<Self> {
        use network_interface::{Addr, NetworkInterface, NetworkInterfaceConfig};

        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(Error::BindDeviceInvalid);
        }

        let ifaces = NetworkInterface::show().map_err(|e| {
            Error::BindDeviceInvalidError(std::io::Error::other(format!(
                "failed to enumerate network interfaces: {e}"
            )))
        })?;

        let parsed_v4 = trimmed.parse::<Ipv4Addr>().ok();
        let parsed_v6 = trimmed.parse::<Ipv6Addr>().ok();
        let parsed_idx = trimmed.parse::<u32>().ok().filter(|&n| n > 0);

        let extract_addrs = |iface: &NetworkInterface| -> (Option<Ipv4Addr>, Option<Ipv6Addr>) {
            let mut v4: Option<Ipv4Addr> = None;
            let mut v6: Option<Ipv6Addr> = None;
            for a in &iface.addr {
                match a {
                    Addr::V4(a4) => {
                        if !a4.ip.is_unspecified() && (v4.is_none() || !a4.ip.is_link_local()) {
                            v4 = Some(a4.ip);
                        }
                    }
                    Addr::V6(a6) => {
                        if !a6.ip.is_unspecified()
                            && !a6.ip.is_unicast_link_local()
                            && v6.is_none()
                        {
                            v6 = Some(a6.ip);
                        }
                    }
                }
            }
            (v4, v6)
        };

        // 1. Match by assigned IPv4 / IPv6 address (most exact when multiple TAP adapters exist)
        let mut matched: Option<(&NetworkInterface, Option<Ipv4Addr>, Option<Ipv6Addr>)> = None;
        if let Some(target_v4) = parsed_v4 {
            for iface in &ifaces {
                if iface
                    .addr
                    .iter()
                    .any(|a| matches!(a, Addr::V4(a4) if a4.ip == target_v4))
                {
                    let (_, v6) = extract_addrs(iface);
                    matched = Some((iface, Some(target_v4), v6));
                    break;
                }
            }
        }
        if matched.is_none() {
            if let Some(target_v6) = parsed_v6 {
                for iface in &ifaces {
                    if iface
                        .addr
                        .iter()
                        .any(|a| matches!(a, Addr::V6(a6) if a6.ip == target_v6))
                    {
                        let (v4, _) = extract_addrs(iface);
                        matched = Some((iface, v4, Some(target_v6)));
                        break;
                    }
                }
            }
        }
        // 2. Match by exact case-insensitive friendly adapter name (e.g. "OpenVPN TAP-Windows6")
        if matched.is_none() {
            for iface in &ifaces {
                if iface.name.eq_ignore_ascii_case(trimmed) {
                    let (v4, v6) = extract_addrs(iface);
                    matched = Some((iface, v4, v6));
                    break;
                }
            }
        }
        // 3. Match by Windows interface index (e.g. "14")
        if matched.is_none() {
            if let Some(idx) = parsed_idx {
                for iface in &ifaces {
                    if iface.index == idx {
                        let (v4, v6) = extract_addrs(iface);
                        matched = Some((iface, v4, v6));
                        break;
                    }
                }
            }
        }
        // 4. Fallback substring match on adapter name
        if matched.is_none() {
            let needle = trimmed.to_ascii_lowercase();
            let hits: Vec<&NetworkInterface> = ifaces
                .iter()
                .filter(|i| i.name.to_ascii_lowercase().contains(&needle))
                .collect();
            if hits.len() == 1 {
                let (v4, v6) = extract_addrs(hits[0]);
                matched = Some((hits[0], v4, v6));
            }
        }

        let Some((iface, ipv4, ipv6)) = matched else {
            return Err(Error::BindDeviceInvalidError(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Windows network adapter '{trimmed}' not found"),
            )));
        };

        let index = NonZeroU32::new(iface.index).ok_or(Error::BindDeviceInvalid)?;
        let cname = CString::new(iface.name.as_str())
            .or_else(|_| CString::new(trimmed))
            .map_err(|_| Error::BindDeviceInvalid)?;

        Ok(Self {
            index,
            name: cname,
            ipv4,
            ipv6,
        })
    }

    pub fn index(&self) -> NonZeroU32 {
        self.index
    }

    pub fn name(&self) -> &str {
        // We constructed from a string so this can't fail
        unsafe { std::str::from_utf8_unchecked(self.name.to_bytes()) }
    }

    #[cfg(windows)]
    pub fn ipv4(&self) -> Option<Ipv4Addr> {
        self.ipv4
    }

    #[cfg(windows)]
    pub fn ipv6(&self) -> Option<Ipv6Addr> {
        self.ipv6
    }

    #[cfg(target_os = "macos")]
    pub fn bind_sref(&self, sref: &socket2::Socket, is_v6: bool) -> crate::Result<()> {
        if is_v6 {
            sref.bind_device_by_index_v6(Some(self.index))
                .map_err(Error::BindDeviceSetDeviceError)
        } else {
            sref.bind_device_by_index_v4(Some(self.index))
                .map_err(Error::BindDeviceSetDeviceError)
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    pub fn bind_sref(&self, sref: &socket2::Socket, _is_v6: bool) -> crate::Result<()> {
        let name = self.name.as_bytes_with_nul();
        sref.bind_device(Some(name))
            .map_err(Error::BindDeviceSetDeviceError)
    }

    #[cfg(windows)]
    pub fn bind_sref(&self, sref: &socket2::Socket, is_v6: bool) -> crate::Result<()> {
        use std::os::windows::io::AsRawSocket;

        const IPPROTO_IP: i32 = 0;
        const IP_UNICAST_IF: i32 = 31;
        const IPPROTO_IPV6: i32 = 41;
        const IPV6_UNICAST_IF: i32 = 31;

        let raw = sref.as_raw_socket() as usize;
        if is_v6 {
            // Winsock2: IPV6_UNICAST_IF expects host byte order
            let idx_ne = self.index.get().to_ne_bytes();
            let rc6 = unsafe {
                setsockopt(
                    raw,
                    IPPROTO_IPV6,
                    IPV6_UNICAST_IF,
                    idx_ne.as_ptr(),
                    idx_ne.len() as i32,
                )
            };
            if rc6 != 0 {
                return Err(Error::BindDeviceSetDeviceError(
                    std::io::Error::last_os_error(),
                ));
            }
            // Best-effort IP_UNICAST_IF too for dual-stack IPv6 sockets carrying IPv4-mapped traffic
            let idx_be = self.index.get().to_be_bytes();
            unsafe {
                setsockopt(
                    raw,
                    IPPROTO_IP,
                    IP_UNICAST_IF,
                    idx_be.as_ptr(),
                    idx_be.len() as i32,
                );
            }
            Ok(())
        } else {
            // Winsock2: IP_UNICAST_IF expects network byte order (big-endian u32)
            let idx_be = self.index.get().to_be_bytes();
            let rc4 = unsafe {
                setsockopt(
                    raw,
                    IPPROTO_IP,
                    IP_UNICAST_IF,
                    idx_be.as_ptr(),
                    idx_be.len() as i32,
                )
            };
            if rc4 != 0 {
                return Err(Error::BindDeviceSetDeviceError(
                    std::io::Error::last_os_error(),
                ));
            }
            Ok(())
        }
    }
}

impl FromStr for BindDevice {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new_from_name(s)
    }
}
