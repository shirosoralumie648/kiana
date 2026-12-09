use std::future::Future;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

use super::*;

fn engine(config: ManagedProxyConfig) -> ManagedProxy {
    ManagedProxy::new(
        config,
        NetworkPolicy::ProxyOnly {
            endpoint: (Ipv4Addr::LOCALHOST, 18987).into(),
            host_addresses: vec![IpAddr::from([8, 8, 4, 4])],
        },
    )
    .unwrap()
}

#[test]
fn package_preset_is_exact_and_denies_override_wildcards() {
    let mut config = ManagedProxyConfig::default();
    assert!(config.allowed_domains().is_empty());
    config.add_preset(ProxyPreset::DevPackages);
    assert_eq!(config.allowed_domains().len(), 9);
    for allowed in ProxyPreset::DevPackages.domains() {
        assert!(config.allowed(allowed));
    }
    assert!(!config.allowed("cdn.github.com"));
    assert!(config.add_allowed_domain("*.packages.example").is_ok());
    assert!(config.add_allowed_domain("**.download.example").is_ok());
    assert!(config.add_denied_domain("secrets.packages.example").is_ok());
    assert!(config.allowed("npm.packages.example"));
    assert!(!config.allowed("other.npm.packages.example"));
    assert!(!config.allowed("npm.evilpackages.example"));
    assert!(config.allowed("other.npm.download.example"));
    assert!(!config.allowed("download.example"));
    let proxy = engine(config);
    let denied = proxy
        .authorize(
            &Target {
                domain: "secrets.packages.example".to_owned(),
                port: 443,
            },
            true,
        )
        .unwrap_err();
    assert_eq!(
        denied.denial().unwrap().reason,
        ProxyDenialReason::ExplicitlyDenied
    );
}

#[test]
fn rejects_ip_literals_and_ambiguous_authorities() {
    for name in [
        "  pypi.org",
        "pypi.org..",
        "pypi.org:443",
        "pypi.org%2e",
        "user@pypi.org",
        "169.254.169.254",
        "0177.0.0.1",
        "0x7f.0000.0000.0001",
        "[64:ff9b::a9fe:a9fe]",
        "pypi\\.org",
        "foo..org",
        "foo.org\r",
        "foo.org。\u{200f}",
    ] {
        assert!(canonical_domain(name).is_err(), "{name}");
    }
    assert_eq!(canonical_domain("PYPI.ORG.").unwrap(), "pypi.org");
    assert_eq!(
        canonical_domain("XN--BCHER-KVA.example").unwrap(),
        "xn--bcher-kva.example"
    );
    #[cfg(target_os = "linux")]
    if let Ok(idna) = canonical_domain("Bücher.example") {
        assert_eq!(idna, "xn--bcher-kva.example");
    }
}

#[cfg(unix)]
#[test]
fn denies_every_internal_mapping_before_a_dial_even_with_other_public_answers() {
    let proxy = engine(ManagedProxyConfig::default());
    let target = Target {
        domain: "pypi.org".to_owned(),
        port: 443,
    };
    for value in [
        "127.0.0.1",
        "10.0.0.1",
        "169.254.169.254",
        "::ffff:a9fe:a9fe",
        "64:ff9b::a9fe:a9fe",
        "fd00:ec2::254",
        "8.8.4.4",
        "ff02::1",
    ] {
        let answers = [
            SocketAddr::new("8.8.8.8".parse().unwrap(), 443),
            SocketAddr::new(value.parse().unwrap(), 443),
        ];
        let denied = proxy.validate_addresses(&target, &answers).unwrap_err();
        assert_eq!(
            denied.denial().unwrap().reason,
            ProxyDenialReason::IneligibleDestination
        );
    }
}

#[tokio::test]
async fn refused_http_domain_is_logged_before_client_can_receive_the_error() {
    let proxy = engine(ManagedProxyConfig::default());
    let (mut client, server) = duplex(1024);
    let log = Mutex::new(Vec::new());
    let (result, expected) = tokio::join!(
        proxy.serve_with_denials(server, |denial| log.lock().unwrap().push(denial.clone())),
        async {
            client
                .write_all(b"CONNECT PYPI.ORG.:443 HTTP/1.1\r\nHost: pypi.org:443\r\n\r\n")
                .await
                .unwrap();
            let mut first = [0; 12];
            client.read_exact(&mut first).await.unwrap();
            assert_eq!(&first, b"HTTP/1.1 403");
            let expected = ProxyDenial {
                domain: Some("pypi.org".to_owned()),
                port: Some(443),
                reason: ProxyDenialReason::NotAllowed,
            };
            assert_eq!(
                log.lock().unwrap().as_slice(),
                std::slice::from_ref(&expected)
            );
            expected
        }
    );
    assert_eq!(result.unwrap_err().denial(), Some(&expected));
}

#[tokio::test]
async fn disallowed_connect_sni_never_reaches_dns() {
    let mut config = ManagedProxyConfig::default();
    config.add_preset(ProxyPreset::PyPi);
    let mut proxy = engine(config);
    proxy.dns_servers.clear();
    let (mut client, server) = duplex(1024);
    let (result, ()) = tokio::join!(proxy.serve(server), async {
        client
            .write_all(b"CONNECT pypi.org:443 HTTP/1.1\r\nHost: pypi.org:443\r\n\r\n")
            .await
            .unwrap();
        let mut response = vec![0; b"HTTP/1.1 200 Connection Established\r\n\r\n".len()];
        client.read_exact(&mut response).await.unwrap();
        assert!(response.starts_with(b"HTTP/1.1 200"));
        client
            .write_all(&tls_hello::test_hello("attacker.example", &[]))
            .await
            .unwrap();
    });
    assert_eq!(
        result.unwrap_err().denial().unwrap().reason,
        ProxyDenialReason::BlockedProtocol
    );
}

#[tokio::test]
async fn socks_rejects_raw_ip_bind_udp_and_unlisted_domains() {
    let proxy = engine(ManagedProxyConfig::default());
    for (address_kind, command, expected) in [(1, 1, 8), (3, 2, 7), (3, 3, 7), (3, 1, 2)] {
        let (mut client, server) = duplex(1024);
        let (result, ()) = tokio::join!(proxy.serve(server), async {
            client.write_all(&[5, 1, 0]).await.unwrap();
            let reply: [u8; 2] = read_array(&mut client).await.unwrap();
            assert_eq!(reply, [5, 0]);
            let mut request = vec![5, command, 0, address_kind];
            if expected == 2 {
                request.push(8);
                request.extend(b"pypi.org");
                request.extend(443_u16.to_be_bytes());
            }
            client.write_all(&request).await.unwrap();
            let reply: [u8; 10] = read_array(&mut client).await.unwrap();
            assert_eq!(reply[1], expected);
        });
        assert!(matches!(result, Err(ProxyError::Denied(_))));
    }
}

struct RejectingTls;

impl ProxyTlsConnector for RejectingTls {
    fn connect<'a>(
        &'a self,
        _: &'a str,
        _: BoxProxyStream,
    ) -> Pin<Box<dyn Future<Output = io::Result<BoxProxyStream>> + Send + 'a>> {
        Box::pin(async { Err(io::Error::from(io::ErrorKind::PermissionDenied)) })
    }
}

#[tokio::test]
async fn credentials_require_a_host_tls_adapter_and_remain_exact_domain_and_redacted() {
    let mut config = ManagedProxyConfig::default();
    let secret = "Bearer confidential-value";
    config
        .bind_authorization("API.GITHUB.COM.", secret.to_owned())
        .unwrap();
    assert!(
        config
            .bind_authorization("*.github.com", secret.to_owned())
            .is_err()
    );
    assert!(
        config
            .bind_authorization("github.com", "Bearer x\r\nExtra: header".to_owned())
            .is_err()
    );
    assert!(config.validate().is_err());
    assert_eq!(config.authorization("api.github.com"), Some(secret));
    assert_eq!(config.authorization("github.com"), None);
    assert_eq!(config.authorization("www.api.github.com"), None);
    assert_eq!(
        config.authorization("api.github.com.attacker.example"),
        None
    );
    assert!(!format!("{config:?}").contains(secret));
    config
        .set_enterprise_upstreams(Some("http://user:test%40secret@proxy.example:80"), None)
        .unwrap();
    assert!(!format!("{config:?}").contains("secret"));
    assert_eq!(
        config.upstream(true).unwrap().authorization.as_deref(),
        Some("Basic dXNlcjp0ZXN0QHNlY3JldA=="),
    );
    config.set_tls_connector(Arc::new(RejectingTls));
    let proxy = engine(config);
    let (tls, _peer) = duplex(512);
    assert!(matches!(
        proxy.verify_tls("api.github.com", Box::new(tls)).await,
        Err(ProxyError::TlsVerification),
    ));
}

struct RecordingTls(Mutex<Vec<String>>);

impl ProxyTlsConnector for RecordingTls {
    fn connect<'a>(
        &'a self,
        verification_name: &'a str,
        stream: BoxProxyStream,
    ) -> Pin<Box<dyn Future<Output = io::Result<BoxProxyStream>> + Send + 'a>> {
        Box::pin(async move {
            self.0.lock().unwrap().push(verification_name.to_owned());
            Ok(stream)
        })
    }
}

#[tokio::test]
async fn forwarding_uses_the_tls_verified_exact_origin_for_credentials() {
    let mut config = ManagedProxyConfig::default();
    let secret = "Bearer confidential-value";
    config
        .bind_authorization("api.github.com", secret.to_owned())
        .unwrap();
    let verifier = Arc::new(RecordingTls(Mutex::new(Vec::new())));
    config.set_tls_connector(verifier.clone());
    let proxy = engine(config);
    for (scheme, domain, carries_credential) in [
        ("https", "api.github.com", true),
        ("https", "github.com", false),
        ("https", "www.api.github.com", false),
        ("https", "api.github.com.attacker.example", false),
        ("http", "api.github.com", false),
    ] {
        let input = format!("GET {scheme}://{domain}/resource HTTP/1.1\r\nHost: {domain}\r\n\r\n");
        let request = http::Request::read(&mut BufReader::new(input.as_bytes()))
            .await
            .unwrap();
        let (stream, _peer) = duplex(512);
        let (_, head) = proxy
            .prepare_origin(&request, Box::new(stream))
            .await
            .unwrap();
        let head = std::str::from_utf8(&head).unwrap();
        assert_eq!(
            head.contains(secret),
            carries_credential,
            "{scheme} {domain}"
        );
    }
    assert_eq!(
        *verifier.0.lock().unwrap(),
        [
            "api.github.com",
            "github.com",
            "www.api.github.com",
            "api.github.com.attacker.example"
        ],
    );
}

#[cfg(unix)]
mod live;
