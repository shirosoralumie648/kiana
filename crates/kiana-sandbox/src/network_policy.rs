//! 出网授权基于实际拨号地址，包含 IPv4-mapped IPv6 和 NAT64 的 IPv4 投影。

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

/// 互斥的目标地址分组。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DestinationGroup {
    Host,
    Metadata,
    Loopback,
    Private,
    LinkLocal,
    Multicast,
    Public,
}

/// 沙箱联网权限。显式完全开放保留已有的直连语义。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NetworkPolicy {
    Disabled,
    ProxyOnly {
        /// 受管代理的地址，只有沙箱到代理的传输可以使用此例外。
        endpoint: SocketAddr,
        /// 宿主或网关的地址，即使使用公网 IP 也屏蔽。
        host_addresses: Vec<IpAddr>,
    },
    FullAccess,
}

impl NetworkPolicy {
    /// 判断实际远端地址。代理自己的监听地址不属于允许的远端目标。
    pub fn allows_destination(&self, address: IpAddr) -> bool {
        match self {
            Self::Disabled => false,
            Self::ProxyOnly {
                endpoint,
                host_addresses,
            } => {
                project_address(address) != project_address(endpoint.ip())
                    && classify_destination(address, host_addresses)
                        == Some(DestinationGroup::Public)
            }
            Self::FullAccess => !project_address(address).is_unspecified(),
        }
    }

    /// 受管代理的拨号入口。校验整组解析结果，再仅使用已校验的数字地址拨号。
    pub fn connect_proxy_destination(
        &self,
        addresses: &[SocketAddr],
        timeout: Duration,
    ) -> io::Result<TcpStream> {
        if !matches!(self, Self::ProxyOnly { .. })
            || addresses.is_empty()
            || addresses
                .iter()
                .any(|address| !self.allows_destination(address.ip()))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "proxy destination is not public or the proxy policy is disabled",
            ));
        }

        let deadline = std::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid proxy connection timeout",
                )
            })?;
        let mut last_error = io::Error::from(io::ErrorKind::TimedOut);
        for address in addresses {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
            match TcpStream::connect_timeout(address, remaining) {
                Ok(stream) => return Ok(stream),
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }
}

/// 将已解析的地址分组。未指定地址不属于任何分组。
pub fn classify_destination(
    address: IpAddr,
    host_addresses: &[IpAddr],
) -> Option<DestinationGroup> {
    let address = project_address(address);
    if address.is_unspecified() {
        return None;
    }
    // 元数据地址优先于用户提供的网关地址及链路本地网段。
    if address == IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))
        || address == IpAddr::V6(Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254))
    {
        return Some(DestinationGroup::Metadata);
    }
    if host_addresses
        .iter()
        .copied()
        .map(project_address)
        .any(|host| host == address)
    {
        return Some(DestinationGroup::Host);
    }
    if address.is_loopback() {
        return Some(DestinationGroup::Loopback);
    }
    if address.is_multicast() {
        return Some(DestinationGroup::Multicast);
    }
    Some(match address {
        IpAddr::V4(address) => classify_ipv4(address),
        IpAddr::V6(address) => classify_ipv6(address),
    })
}

fn project_address(address: IpAddr) -> IpAddr {
    let IpAddr::V6(address) = address else {
        return address;
    };
    if let Some(mapped) = address.to_ipv4_mapped() {
        return IpAddr::V4(mapped);
    }
    let octets = address.octets();
    if octets[..12] == [0, 0x64, 0xff, 0x9b, 0, 0, 0, 0, 0, 0, 0, 0] {
        return IpAddr::V4(Ipv4Addr::new(
            octets[12], octets[13], octets[14], octets[15],
        ));
    }
    IpAddr::V6(address)
}

fn classify_ipv4(address: Ipv4Addr) -> DestinationGroup {
    if address.is_link_local() {
        return DestinationGroup::LinkLocal;
    }
    let [first, second, third, _] = address.octets();
    if address.is_private()
        || address.is_broadcast()
        || address.is_documentation()
        || matches!(
            (first, second, third),
            (0 | 240..=255, _, _)
                | (100, 64..=127, _)
                | (192, 0, 0)
                | (192, 88, 99)
                | (198, 18 | 19, _)
        )
    {
        return DestinationGroup::Private;
    }
    DestinationGroup::Public
}

fn classify_ipv6(address: Ipv6Addr) -> DestinationGroup {
    if address.is_unicast_link_local() {
        return DestinationGroup::LinkLocal;
    }
    let [first, second, ..] = address.segments();
    // Only publicly routed global unicast addresses are proxy eligible. Transition
    // ranges with other embedded-address formats are denied as a whole.
    if first & 0xe000 != 0x2000
        || first == 0x2002
        || (first == 0x2001 && (second < 0x0200 || second == 0x0db8))
        || (first == 0x3fff && second <= 0x0fff)
    {
        return DestinationGroup::Private;
    }
    DestinationGroup::Public
}
