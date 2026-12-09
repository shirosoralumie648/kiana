//! Ask only a trusted recursive resolver about an already approved absolute
//! name. Keep the CNAME chain and both address families for the host checks.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::{ProxyError, canonical_domain};

const DNS_PORT: u16 = 53;
const A: u16 = 1;
const AAAA: u16 = 28;
const CNAME: u16 = 5;
const CLASS_IN: u16 = 1;
const DNS_ID: u16 = 47;
const MAX_NAMESERVERS: usize = 3;
const MAX_RECORDS: usize = 128;
const MAX_ALIAS_DEPTH: usize = 16;
const DNS_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub(super) struct Resolved {
    pub(super) aliases: BTreeSet<String>,
    pub(super) addresses: BTreeSet<IpAddr>,
}

pub(super) fn system_servers() -> Vec<SocketAddr> {
    // Only numeric nameserver entries are used. Search suffixes, hosts files,
    // mDNS and local NSS plugins cannot rewrite an approved domain.
    let Ok(config) = std::fs::read_to_string("/etc/resolv.conf") else {
        return Vec::new();
    };
    config
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            if fields.next() != Some("nameserver") {
                return None;
            }
            let ip = fields.next()?.parse::<IpAddr>().ok()?;
            Some(SocketAddr::new(ip, DNS_PORT))
        })
        .take(MAX_NAMESERVERS)
        .collect()
}

pub(super) async fn resolve(servers: &[SocketAddr], domain: &str) -> Result<Resolved, ProxyError> {
    let (v4, v6) = tokio::try_join!(lookup(servers, domain, A), lookup(servers, domain, AAAA))?;
    let mut resolved = v4;
    resolved.aliases.extend(v6.aliases);
    resolved.addresses.extend(v6.addresses);
    if resolved.addresses.is_empty() {
        return Err(ProxyError::Resolution);
    }
    Ok(resolved)
}

async fn lookup(servers: &[SocketAddr], domain: &str, kind: u16) -> Result<Resolved, ProxyError> {
    let packet = query(domain, kind);
    for server in servers {
        let response = timeout(DNS_TIMEOUT, exchange(*server, &packet)).await;
        if let Ok(Ok(response)) = response {
            // A policy-relevant answer must never be discarded in favor of a
            // more permissive answer from another resolver.
            return parse(&response, domain, kind).ok_or(ProxyError::Resolution);
        }
    }
    Err(ProxyError::Resolution)
}

async fn exchange(server: SocketAddr, packet: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut stream = TcpStream::connect(server).await?;
    stream.write_u16(packet.len() as u16).await?;
    stream.write_all(packet).await?;
    let mut response = vec![0; usize::from(stream.read_u16().await?)];
    stream.read_exact(&mut response).await?;
    Ok(response)
}

fn query(domain: &str, kind: u16) -> Vec<u8> {
    // The question is always sent as an absolute wire-format name. A dedicated
    // TCP connection carries one query, so no shared transaction IDs exist.
    let mut packet = Vec::new();
    for field in [DNS_ID, 0x0100, 1, 0, 0, 0] {
        packet.extend(field.to_be_bytes());
    }
    for label in domain.split('.') {
        packet.push(label.len() as u8);
        packet.extend(label.as_bytes());
    }
    packet.push(0);
    packet.extend(kind.to_be_bytes());
    packet.extend(CLASS_IN.to_be_bytes());
    packet
}

#[derive(Default)]
struct Answer {
    aliases: BTreeSet<String>,
    addresses: BTreeSet<IpAddr>,
}

fn parse(packet: &[u8], domain: &str, kind: u16) -> Option<Resolved> {
    let mut offset = 0;
    if take_u16(packet, &mut offset)? != DNS_ID {
        return None;
    }
    let flags = take_u16(packet, &mut offset)?;
    // Require response, standard query, no error, no truncation.
    if flags & 0xfa0f != 0x8000 || take_u16(packet, &mut offset)? != 1 {
        return None;
    }
    let answer_count = usize::from(take_u16(packet, &mut offset)?);
    if answer_count > MAX_RECORDS {
        return None;
    }
    take(packet, &mut offset, 4)?; // Authority and additional counts.
    if take_name(packet, &mut offset)? != domain
        || take_u16(packet, &mut offset)? != kind
        || take_u16(packet, &mut offset)? != CLASS_IN
    {
        return None;
    }

    let mut by_owner = BTreeMap::<String, Answer>::new();
    for _ in 0..answer_count {
        let owner = take_name(packet, &mut offset)?;
        let record_kind = take_u16(packet, &mut offset)?;
        let class = take_u16(packet, &mut offset)?;
        take(packet, &mut offset, 4)?; // TTL.
        let data_len = usize::from(take_u16(packet, &mut offset)?);
        let mut data_offset = offset;
        let data = take(packet, &mut offset, data_len)?;
        if class != CLASS_IN || (record_kind != CNAME && record_kind != kind) {
            continue;
        }
        let answer = by_owner.entry(owner).or_default();
        match record_kind {
            CNAME => {
                let alias = take_name(packet, &mut data_offset)?;
                if data_offset != offset {
                    return None;
                }
                answer.aliases.insert(alias);
            }
            A => {
                let ipv4: [u8; 4] = data.try_into().ok()?;
                answer.addresses.insert(IpAddr::V4(Ipv4Addr::from(ipv4)));
            }
            AAAA => {
                let ipv6: [u8; 16] = data.try_into().ok()?;
                answer.addresses.insert(IpAddr::V6(Ipv6Addr::from(ipv6)));
            }
            _ => return None,
        }
    }

    let mut resolved = Resolved::default();
    let mut owner = domain;
    for _ in 0..MAX_ALIAS_DEPTH {
        let Some(answer) = by_owner.get(owner) else {
            return Some(resolved);
        };
        if answer.aliases.is_empty() {
            resolved.addresses.clone_from(&answer.addresses);
            return Some(resolved);
        }
        if answer.aliases.len() != 1 || !answer.addresses.is_empty() {
            return None;
        }
        owner = answer.aliases.first()?;
        if owner == domain || !resolved.aliases.insert(owner.to_owned()) {
            return None;
        }
    }
    None
}

fn take_name(packet: &[u8], offset: &mut usize) -> Option<String> {
    let mut cursor = *offset;
    let mut name = String::new();
    let mut followed_pointer = false;
    let mut pointers = 0;
    loop {
        let length = usize::from(*packet.get(cursor)?);
        if length & 0xc0 == 0xc0 {
            let second = *packet.get(cursor + 1)?;
            let next = ((length & 0x3f) << 8) | usize::from(second);
            pointers += 1;
            if next >= cursor || pointers > MAX_ALIAS_DEPTH {
                return None;
            }
            if !followed_pointer {
                *offset = cursor + 2;
                followed_pointer = true;
            }
            cursor = next;
        } else if length <= 63 {
            cursor += 1;
            if length == 0 {
                if !followed_pointer {
                    *offset = cursor;
                }
                return canonical_domain(&name).ok();
            }
            if !name.is_empty() {
                name.push('.');
            }
            let label = take(packet, &mut cursor, length)?;
            if !label
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
            {
                return None;
            }
            name.push_str(std::str::from_utf8(label).ok()?);
            if name.len() > 253 {
                return None;
            }
        } else {
            return None;
        }
    }
}

fn take<'a>(packet: &'a [u8], offset: &mut usize, length: usize) -> Option<&'a [u8]> {
    let result = packet.get(*offset..offset.checked_add(length)?)?;
    *offset += length;
    Some(result)
}

fn take_u16(packet: &[u8], offset: &mut usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        take(packet, offset, 2)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(owner: &[u8], ip: [u8; 4]) -> Vec<u8> {
        [owner, &[0, 1, 0, 1, 0, 0, 0, 60, 0, 4], &ip].concat()
    }

    #[test]
    fn absolute_query_has_no_search_suffix_and_preserves_alias_chain() {
        let mut packet = query("pypi.org", A);
        packet[2..4].copy_from_slice(&[0x81, 0x80]);
        packet[6..8].copy_from_slice(&2_u16.to_be_bytes());
        let alias = b"\x03cdn\x07example\x03com\x00";
        packet.extend([
            0xc0,
            12,
            0,
            CNAME as u8,
            0,
            1,
            0,
            0,
            0,
            60,
            0,
            alias.len() as u8,
        ]);
        let alias_offset = packet.len();
        packet.extend(alias);
        packet.extend(address(&[0xc0, alias_offset as u8], [8, 8, 8, 8]));
        let resolved = parse(&packet, "pypi.org", A).unwrap();
        assert_eq!(
            resolved.aliases,
            BTreeSet::from(["cdn.example.com".to_owned()])
        );
        assert_eq!(
            resolved.addresses,
            BTreeSet::from([IpAddr::from([8, 8, 8, 8])])
        );
        assert!(parse(&packet, "other.org", A).is_none());
    }

    #[test]
    fn all_answers_on_the_chain_are_retained_for_guarding() {
        let mut packet = query("pypi.org", A);
        packet[2..4].copy_from_slice(&[0x81, 0x80]);
        packet[6..8].copy_from_slice(&2_u16.to_be_bytes());
        packet.extend(address(&[0xc0, 12], [8, 8, 8, 8]));
        packet.extend(address(&[0xc0, 12], [169, 254, 169, 254]));
        assert_eq!(parse(&packet, "pypi.org", A).unwrap().addresses.len(), 2);
    }

    #[test]
    fn forward_compression_pointer_and_truncated_response_are_rejected() {
        let mut packet = query("pypi.org", A);
        packet[2..4].copy_from_slice(&[0x81, 0x80]);
        packet[6..8].copy_from_slice(&1_u16.to_be_bytes());
        let position = packet.len();
        packet.extend(address(&[0xc0, position as u8], [8, 8, 8, 8]));
        assert!(parse(&packet, "pypi.org", A).is_none());
        packet[2] |= 2;
        assert!(parse(&packet, "pypi.org", A).is_none());
    }
}
