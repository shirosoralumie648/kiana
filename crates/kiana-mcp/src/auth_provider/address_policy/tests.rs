use super::*;
use crate::auth_provider::{FETCH_SOURCE, FetchInit, FetchResponse, McpFetch, ReqwestFetch};

fn url(value: &str) -> Url {
    Url::parse(value).unwrap()
}

#[test]
fn address_classes_cover_local_and_public_ranges() {
    for (host, expected) in [
        ("example.com", AddressClass::Public),
        ("localhost.", AddressClass::Loopback),
        ("server.localhost", AddressClass::Loopback),
        ("127.9.8.7", AddressClass::Loopback),
        ("[::1]", AddressClass::Loopback),
        ("[::ffff:127.0.0.1]", AddressClass::Loopback),
        ("10.0.0.1", AddressClass::Private),
        ("100.64.0.1", AddressClass::Private),
        ("[fd00::1]", AddressClass::Private),
        ("169.254.169.254", AddressClass::Blocked),
        ("100.100.100.200", AddressClass::Blocked),
        ("[fd00:ec2::254]", AddressClass::Blocked),
        ("metadata.google.internal.", AddressClass::Blocked),
    ] {
        assert_eq!(
            AddressClass::of_url(&url(&format!("https://{host}"))),
            expected,
            "{host}"
        );
    }
}

#[tokio::test]
async fn oauth_address_policy_classifies_both_source_and_target_dns() {
    let resolve = async |host: &str| {
        let ip = match host {
            "mcp.internal.example" => "10.0.0.1:0",
            "login.internal.example" => "10.0.0.2:0",
            "blocked.internal.example" => "169.254.1.1:0",
            "mixed.internal.example" => {
                return Ok(vec![
                    "192.0.2.1:0".parse().unwrap(),
                    "10.0.0.1:0".parse().unwrap(),
                ]);
            }
            "mcp.public.example" => "192.0.2.1:0",
            _ => panic!("unexpected lookup for {host}"),
        };
        Ok(vec![ip.parse().unwrap()])
    };
    let private = url("https://mcp.internal.example/api");
    let public = url("https://mcp.public.example/api");

    for target in [
        "https://mcp.internal.example/.well-known/configuration",
        "https://login.internal.example/",
        "https://10.0.0.2/",
    ] {
        let target = url(target);
        assert_eq!(
            classify_target_with(Some(&private), &target, &resolve)
                .await
                .unwrap(),
            AddressClass::Private,
        );
        assert!(
            classify_target_with(Some(&public), &target, &resolve)
                .await
                .is_err()
        );
    }

    for target in [
        "https://blocked.internal.example/",
        "https://localhost/",
        "https://100.100.100.200/",
    ] {
        assert!(
            classify_target_with(Some(&private), &url(target), &resolve)
                .await
                .is_err()
        );
        assert!(
            classify_target_with(Some(&public), &url(target), &resolve)
                .await
                .is_err()
        );
    }
    assert!(
        classify_target_with(
            Some(&url("https://mixed.internal.example/")),
            &private,
            &resolve,
        )
        .await
        .is_err()
    );
}

#[test]
fn discovery_preserves_the_configured_address_class() {
    let public = url("https://mcp.example");
    let private = url("https://10.0.0.1");
    let loopback = url("http://localhost.");
    assert!(validate_remote_target(&public, &url("https://auth.example")).is_ok());
    assert!(validate_remote_target(&public, &private).is_err());
    assert!(validate_remote_target(&public, &url("https://127.0.0.1")).is_err());
    assert!(validate_remote_target(&private, &url("https://10.0.0.2")).is_ok());
    assert!(validate_remote_target(&private, &public).is_ok());
    assert!(validate_remote_target(&loopback, &url("http://127.0.0.99")).is_ok());
    assert!(validate_remote_target(&url("https://localhost"), &loopback).is_err());
    assert!(validate_remote_target(&private, &url("https://169.254.169.254")).is_err());
}

#[test]
fn default_redirect_policy_checks_origin_and_hop_count() {
    let base = url("https://example.com/a");
    assert_eq!(
        validate_redirect(
            std::slice::from_ref(&base),
            &url("https://example.com/b"),
            &[]
        ),
        Ok(())
    );
    assert_eq!(
        validate_redirect(
            std::slice::from_ref(&base),
            &url("http://example.com/b"),
            &[],
        ),
        Err("refusing to follow an HTTPS-to-HTTP endpoint")
    );
    for target in ["https://other.example/b", "https://example.com:8443/b"] {
        assert_eq!(
            validate_redirect(std::slice::from_ref(&base), &url(target), &[]),
            Err("cross-origin redirects require an allowlisted public HTTPS OAuth metadata origin")
        );
    }
    let allowlisted = vec![url("https://auth.corp.example").origin()];
    assert_eq!(
        validate_redirect(
            std::slice::from_ref(&base),
            &url("https://auth.corp.example/.well-known/oauth-authorization-server"),
            &allowlisted,
        ),
        Ok(())
    );
    assert_eq!(
        validate_redirect(
            std::slice::from_ref(&base),
            &url("https://other.example/b"),
            &allowlisted,
        ),
        Err("cross-origin redirects require an allowlisted public HTTPS OAuth metadata origin")
    );
    assert_eq!(
        validate_redirect(
            std::slice::from_ref(&base),
            &url("ftp://example.com/b"),
            &[]
        ),
        Err("redirect target must use http or https")
    );
    let chain = vec![base.clone(); DEFAULT_MAX_REDIRECTS];
    assert_eq!(
        validate_redirect(&chain, &base, &[]),
        Err("too many redirects")
    );
}

#[test]
fn environment_configuration_selects_valid_proxies() {
    let environment = EnvironmentProxies::read(|name| match name {
        "HTTP_PROXY" => Some("proxy.example:3128".to_owned()),
        "http_proxy" => Some("ignored.example:3128".to_owned()),
        "https_proxy" => Some("http://secure-proxy.example:8080".to_owned()),
        "ALL_PROXY" => Some("http://169.254.169.254:80".to_owned()),
        "NO_PROXY" => Some(".internal.example".to_owned()),
        _ => None,
    });
    assert_eq!(environment.hosts, ["proxy.example", "secure-proxy.example"]);
    assert_eq!(environment.proxies.len(), 2);
}

#[test]
fn dns_answers_must_have_a_consistent_address_class() {
    let answer = |address: &str| address.parse::<SocketAddr>().unwrap();
    assert_eq!(
        address_class(&[answer("10.0.0.1:0"), answer("[fd00::1]:0")]),
        Ok(AddressClass::Private)
    );
    assert!(address_class(&[answer("198.51.100.1:0"), answer("10.0.0.1:0")]).is_err());
}

#[tokio::test]
async fn source_scope_is_available_to_legacy_fetch_wrappers() {
    struct ObservingFetch;

    #[async_trait::async_trait]
    impl McpFetch for ObservingFetch {
        async fn fetch(
            &self,
            _url: &Url,
            _init: FetchInit,
        ) -> Result<FetchResponse, McpTransportError> {
            FETCH_SOURCE.with(|source| assert_eq!(source.host_str(), Some("mcp.example")));
            Ok(FetchResponse::from_bytes(
                200,
                http::HeaderMap::new(),
                Vec::new(),
            ))
        }
    }

    let result = ObservingFetch
        .fetch_with_source(
            &url("https://mcp.example"),
            &url("https://auth.example"),
            FetchInit::get(),
        )
        .await
        .unwrap();
    assert!(result.ok());
    assert!(FETCH_SOURCE.try_with(|_| ()).is_err());
}

#[tokio::test]
async fn http_proxy_configuration_forwards_the_request() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        assert_eq!(line, "GET http://192.0.2.42/mcp HTTP/1.1\r\n");
        while !line.is_empty() && line != "\r\n" {
            line.clear();
            socket.read_line(&mut line).await.unwrap();
        }
        socket
            .write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
    });
    let environment =
        EnvironmentProxies::read(|name| (name == "HTTP_PROXY").then(|| proxy.clone()));
    let client = ReqwestFetch {
        client: build_client(AddressClass::Public, &environment, Vec::new()),
        scoped: None,
    };
    let response = client
        .fetch(
            &url("http://192.0.2.42/mcp"),
            FetchInit::get().with_timeout(Some(std::time::Duration::from_secs(2))),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    server.await.unwrap();
}
