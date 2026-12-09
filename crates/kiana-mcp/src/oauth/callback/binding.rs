use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use tokio::net::{TcpListener, lookup_host};

use super::{OAuthCallbackServerOptions, OAuthFailure};

const IPV4_LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const IPV6_LOOPBACK: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);
const EPHEMERAL_LOCALHOST_ATTEMPTS: usize = 4;

pub(super) async fn bind(
    options: &OAuthCallbackServerOptions,
    candidate_ports: &[u16],
) -> Result<(Vec<TcpListener>, u16, String), OAuthFailure> {
    let explicit_redirect = options.redirect_host.as_deref().map(unbracket_host);
    let preferred_ip =
        explicit_redirect.filter(|name| name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()));
    let host = unbracket_host(
        options
            .host
            .as_deref()
            .or(preferred_ip)
            .unwrap_or("127.0.0.1"),
    );
    // A browser may send the code to either address of localhost. Retain both
    // listeners or give up the port if another process owns either address.
    let advertise_localhost = explicit_redirect.is_some_and(is_localhost);
    let addresses = loopback_addresses(host, explicit_redirect).await?;
    let mut failures = Vec::new();
    for port in ordered_ports(options.port, candidate_ports) {
        let attempts = if advertise_localhost && port == 0 {
            EPHEMERAL_LOCALHOST_ATTEMPTS
        } else {
            1
        };
        for _ in 0..attempts {
            match bind_port(&addresses, port, advertise_localhost).await {
                Ok((listeners, bound)) => {
                    let redirect_host = explicit_redirect.map_or_else(
                        || {
                            // Publish the actual numeric address when a hostname
                            // can resolve to a family we did not bind.
                            match host.parse::<IpAddr>() {
                                Ok(configured) if configured == bound.ip() => host.to_owned(),
                                _ => bound.ip().to_string(),
                            }
                        },
                        str::to_owned,
                    );
                    return Ok((listeners, bound.port(), redirect_host));
                }
                Err(errors) => {
                    let port_conflict = errors
                        .iter()
                        .any(|(_, error)| error.kind() == ErrorKind::AddrInUse);
                    failures.extend(
                        errors
                            .into_iter()
                            .map(|(address, error)| format!("{address} ({})", bind_reason(&error))),
                    );
                    if !port_conflict {
                        break;
                    }
                }
            }
        }
    }
    Err(OAuthFailure::error(format!(
        "Could not open the local OAuth callback listener. Tried {}. Free an occupied port or select another callback port allowed by your OAuth provider, then retry sign-in.",
        failures.join(", ")
    )))
}

async fn bind_port(
    addresses: &[IpAddr],
    port: u16,
    advertise_localhost: bool,
) -> Result<(Vec<TcpListener>, SocketAddr), Vec<(SocketAddr, io::Error)>> {
    let mut failures = Vec::new();
    let mut listeners = Vec::new();
    let mut first_bound = None::<SocketAddr>;
    for &ip in addresses {
        let address = SocketAddr::new(ip, first_bound.as_ref().map_or(port, SocketAddr::port));
        let result = async {
            let listener = TcpListener::bind(address).await?;
            let bound = listener.local_addr()?;
            Ok::<_, io::Error>((listener, bound))
        }
        .await;
        match result {
            Ok((listener, bound)) => {
                listeners.push(listener);
                first_bound.get_or_insert(bound);
                if !advertise_localhost {
                    break;
                }
            }
            Err(error) => {
                let must_abandon_port = advertise_localhost && !address_family_unavailable(&error);
                failures.push((address, error));
                if must_abandon_port {
                    return Err(failures);
                }
            }
        }
    }
    match first_bound {
        Some(bound) => Ok((listeners, bound)),
        None => Err(failures),
    }
}

pub(super) fn address_family_unavailable(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        ErrorKind::AddrNotAvailable | ErrorKind::Unsupported
    ) {
        return true;
    }
    #[cfg(unix)]
    {
        matches!(
            error.raw_os_error(),
            Some(libc::EAFNOSUPPORT | libc::EPROTONOSUPPORT)
        )
    }
    #[cfg(windows)]
    {
        // Winsock WSAEAFNOSUPPORT and WSAEPROTONOSUPPORT.
        matches!(error.raw_os_error(), Some(10047 | 10043))
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

fn is_localhost(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.eq_ignore_ascii_case("localhost.")
}

fn unbracket_host(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
}

fn ordered_ports(preferred: Option<u16>, candidate_ports: &[u16]) -> Vec<u16> {
    let mut ports: Vec<_> = preferred.into_iter().collect();
    for &port in candidate_ports {
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    if ports.is_empty() {
        ports.push(0);
    }
    ports
}

async fn loopback_addresses(
    host: &str,
    redirect_host: Option<&str>,
) -> Result<Vec<IpAddr>, OAuthFailure> {
    let mut addresses = if is_localhost(host) {
        vec![IPV4_LOOPBACK, IPV6_LOOPBACK]
    } else if let Ok(ip) = host.parse::<IpAddr>() {
        let mut addresses = vec![ip];
        if redirect_host.is_none_or(is_localhost) {
            match ip {
                IPV4_LOOPBACK => addresses.push(IPV6_LOOPBACK),
                IPV6_LOOPBACK => addresses.push(IPV4_LOOPBACK),
                _ => {}
            }
        }
        addresses
    } else {
        lookup_host((host, 0))
            .await
            .map_err(|error| {
                OAuthFailure::error(format!(
                    "Could not resolve the OAuth callback host '{host}'. The host must resolve to a local loopback address ({error}). Use localhost, 127.0.0.1, or [::1] and retry sign-in."
                ))
            })?
            .map(|address| address.ip())
            .collect()
    };
    addresses.retain(IpAddr::is_loopback);
    if let Some(pinned_ip) = redirect_host.and_then(|name| name.parse::<IpAddr>().ok()) {
        if addresses.contains(&pinned_ip) {
            return Ok(vec![pinned_ip]);
        }
        return Err(OAuthFailure::error(
            "The OAuth callback listener cannot serve the configured redirect address. The listener host and the numeric redirect address must select the same loopback interface. Set the listener host to the redirect address and retry sign-in.",
        ));
    }
    if redirect_host.is_some_and(is_localhost) {
        if let Some(&first) = addresses
            .iter()
            .find(|&&ip| matches!(ip, IPV4_LOOPBACK | IPV6_LOOPBACK))
        {
            return if first == IPV4_LOOPBACK {
                Ok(vec![IPV4_LOOPBACK, IPV6_LOOPBACK])
            } else {
                Ok(vec![IPV6_LOOPBACK, IPV4_LOOPBACK])
            };
        }
        return Err(OAuthFailure::error(format!(
            "The OAuth callback listener cannot serve the localhost redirect URI. The configured host '{host}' does not resolve to 127.0.0.1 or [::1]. Choose a localhost loopback address and retry sign-in."
        )));
    }
    if addresses.is_empty() {
        return Err(OAuthFailure::error(format!(
            "The OAuth callback listener requires a loopback address. The configured host '{host}' has no local loopback address. Use localhost, 127.0.0.1, or [::1] and retry sign-in."
        )));
    }
    Ok(addresses)
}

fn bind_reason(error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::AddrInUse => "port already in use".to_owned(),
        ErrorKind::PermissionDenied => "permission denied".to_owned(),
        ErrorKind::AddrNotAvailable => "loopback address unavailable".to_owned(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_ports_keep_order_and_system_allocation_is_opt_in() {
        assert_eq!(ordered_ports(None, &[]), [0]);
        assert_eq!(ordered_ports(Some(4111), &[]), [4111]);
        assert_eq!(ordered_ports(None, &[4112, 4111]), [4112, 4111]);
        assert_eq!(
            ordered_ports(Some(4111), &[4112, 4111, 0, 4112]),
            [4111, 4112, 0]
        );
    }

    #[tokio::test]
    async fn canonical_loopback_can_fall_back_in_either_direction() {
        assert_eq!(
            loopback_addresses("127.0.0.1", None).await.unwrap(),
            [IPV4_LOOPBACK, IPV6_LOOPBACK]
        );
        assert_eq!(
            loopback_addresses("::1", None).await.unwrap(),
            [IPV6_LOOPBACK, IPV4_LOOPBACK]
        );
        assert_eq!(
            loopback_addresses("127.0.0.1", Some("localhost"))
                .await
                .unwrap(),
            [IPV4_LOOPBACK, IPV6_LOOPBACK]
        );
        assert_eq!(
            loopback_addresses("localhost", Some("::1")).await.unwrap(),
            [IPV6_LOOPBACK]
        );
        assert_eq!(
            loopback_addresses("::1", Some("::1")).await.unwrap(),
            [IPV6_LOOPBACK]
        );
        assert_eq!(
            loopback_addresses("::1", Some("localhost")).await.unwrap(),
            [IPV6_LOOPBACK, IPV4_LOOPBACK]
        );
    }

    #[test]
    fn bind_failures_distinguish_unavailable_families_from_occupied_ports() {
        let occupied = io::Error::from(ErrorKind::AddrInUse);
        let unavailable = io::Error::from(ErrorKind::AddrNotAvailable);
        let denied = io::Error::from(ErrorKind::PermissionDenied);
        assert_eq!(bind_reason(&occupied), "port already in use");
        assert_eq!(bind_reason(&unavailable), "loopback address unavailable");
        assert_eq!(bind_reason(&denied), "permission denied");
        assert!(!address_family_unavailable(&occupied));
        assert!(address_family_unavailable(&unavailable));
        assert!(!address_family_unavailable(&denied));
    }

    #[tokio::test]
    async fn numeric_redirect_cannot_point_to_an_unbound_address() {
        let error = loopback_addresses("127.0.0.1", Some("::1"))
            .await
            .expect_err("the advertised address must match the listener");
        assert!(error.message().contains("same loopback interface"));
    }
}
