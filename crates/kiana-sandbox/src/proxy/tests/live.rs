//! Socket fixture for an approved host. It needs permission to create TCP
//! sockets but never opens a connection to an external interface.

use tokio::net::TcpListener;

use super::*;

#[derive(Clone, Copy)]
enum ClientKind {
    Http,
    Connect,
    Socks,
}

#[tokio::test]
#[ignore = "requires host loopback TCP"]
async fn pinned_enterprise_transport_for_http_connect_and_socks() {
    timeout(Duration::from_secs(8), async {
        for protocol in [ClientKind::Http, ClientKind::Connect, ClientKind::Socks] {
            let dns = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = configured_proxy(&dns, &upstream);
            let (mut client, local_proxy_stream) = duplex(8192);
            let hello = tls_hello::test_hello("pypi.org", &[]);
            let (served, (), (), ()) = tokio::join!(
                proxy.serve(local_proxy_stream),
                dummy_dns(&dns),
                dummy_upstream(&upstream, protocol, &hello),
                exercise_client(&mut client, protocol, &hello),
            );
            served.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires host loopback TCP"]
async fn enterprise_407_never_falls_back_to_direct_origin() {
    timeout(Duration::from_secs(8), async {
        let dns = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = configured_proxy(&dns, &upstream);
        let (mut client, local_proxy_stream) = duplex(8192);
        let (served, (), (), ()) = tokio::join!(
            proxy.serve(local_proxy_stream),
            dummy_dns(&dns),
            async {
                let (upstream_peer, _) = upstream.accept().await.unwrap();
                let mut upstream_peer = BufReader::new(upstream_peer);
                let request = http::read_head(&mut upstream_peer).await.unwrap();
                assert!(request.starts_with(b"CONNECT 8.8.8.8:80 HTTP/1.1\r\n"));
                upstream_peer
                    .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                    .await
                    .unwrap();
            },
            async {
                client
                    .write_all(b"GET http://pypi.org/index HTTP/1.1\r\nHost: pypi.org\r\n\r\n")
                    .await
                    .unwrap();
                let mut response = Vec::new();
                client.read_to_end(&mut response).await.unwrap();
                assert!(response.starts_with(b"HTTP/1.1 502 Bad Gateway\r\n"));
                assert!(!response.windows(5).any(|part| part == b"Basic"));
            },
        );
        assert!(matches!(served, Err(ProxyError::UpstreamAuthentication)));
    })
    .await
    .unwrap();
}

fn configured_proxy(dns: &TcpListener, upstream: &TcpListener) -> ManagedProxy {
    let mut config = ManagedProxyConfig::default();
    config.add_preset(ProxyPreset::PyPi);
    config.allow_http("pypi.org").unwrap();
    config
        .set_dns_servers(vec![dns.local_addr().unwrap()])
        .unwrap();
    config
        .set_enterprise_upstreams(
            Some(&format!(
                "http://tenant:password@{}",
                upstream.local_addr().unwrap()
            )),
            None,
        )
        .unwrap();
    engine(config)
}

async fn dummy_dns(dns: &TcpListener) {
    for _ in 0..2 {
        let (mut resolver, _) = dns.accept().await.unwrap();
        let length = resolver.read_u16().await.unwrap();
        let mut query = vec![0; usize::from(length)];
        resolver.read_exact(&mut query).await.unwrap();
        assert_eq!(&query[12..22], b"\x04pypi\x03org\x00");
        assert_eq!(query.len(), 26);
        query[2..4].copy_from_slice(&[0x81, 0x80]);
        if query[23] == 1 {
            query[6..8].copy_from_slice(&1_u16.to_be_bytes());
            query.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 8, 8, 8, 8]);
        } else {
            assert_eq!(query[23], 28);
        }
        resolver.write_u16(query.len() as u16).await.unwrap();
        resolver.write_all(&query).await.unwrap();
    }
}

async fn dummy_upstream(upstream: &TcpListener, protocol: ClientKind, hello: &[u8]) {
    let (upstream_peer, _) = upstream.accept().await.unwrap();
    let mut upstream_peer = BufReader::new(upstream_peer);
    let request = http::read_head(&mut upstream_peer).await.unwrap();
    let outgoing_port = if matches!(protocol, ClientKind::Http) {
        80
    } else {
        443
    };
    assert!(
        request.starts_with(format!("CONNECT 8.8.8.8:{outgoing_port} HTTP/1.1\r\n").as_bytes())
    );
    assert!(
        String::from_utf8(request)
            .unwrap()
            .contains("Proxy-Authorization: Basic dGVuYW50OnBhc3N3b3Jk\r\n")
    );
    upstream_peer
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .unwrap();
    if matches!(protocol, ClientKind::Http) {
        let origin_request = http::read_head(&mut upstream_peer).await.unwrap();
        assert_eq!(
            &origin_request,
            b"GET /index HTTP/1.1\r\nHost: pypi.org\r\nConnection: close\r\n\r\n"
        );
        upstream_peer
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nfixture\n",
            )
            .await
            .unwrap();
    } else {
        let mut captured = vec![0; hello.len()];
        upstream_peer.read_exact(&mut captured).await.unwrap();
        assert_eq!(&captured, hello);
        upstream_peer.write_all(b"fixture\n").await.unwrap();
    }
}

async fn exercise_client(
    client: &mut (impl AsyncRead + AsyncWrite + Unpin),
    protocol: ClientKind,
    hello: &[u8],
) {
    match protocol {
        ClientKind::Http => {
            client
                .write_all(b"GET http://pypi.org/index HTTP/1.1\r\nHost: pypi.org\r\n\r\n")
                .await
                .unwrap();
        }
        ClientKind::Connect => {
            client
                .write_all(b"CONNECT pypi.org:443 HTTP/1.1\r\nHost: pypi.org:443\r\n\r\n")
                .await
                .unwrap();
            let response: [u8; 39] = read_array(client).await.unwrap();
            assert_eq!(&response, b"HTTP/1.1 200 Connection Established\r\n\r\n");
        }
        ClientKind::Socks => {
            client.write_all(&[5, 1, 0]).await.unwrap();
            assert_eq!(read_array::<2>(client).await.unwrap(), [5, 0]);
            client
                .write_all(b"\x05\x01\x00\x03\x08pypi.org\x01\xbb")
                .await
                .unwrap();
            assert_eq!(
                read_array::<10>(client).await.unwrap(),
                [5, 0, 0, 1, 0, 0, 0, 0, 0, 0]
            );
        }
    }
    if !matches!(protocol, ClientKind::Http) {
        client.write_all(hello).await.unwrap();
    }
    client.shutdown().await.unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).await.unwrap();
    assert!(response.ends_with(b"fixture\n"));
}
