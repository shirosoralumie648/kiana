use super::*;

const MALFORMED_RESPONSE: &str = concat!(
    "HTTP/1.1 400 Bad Request\r\n",
    "cache-control: no-store\r\n",
    "pragma: no-cache\r\n",
    "referrer-policy: no-referrer\r\n",
    "Connection: close\r\n\r\n"
);

#[test]
fn callback_addresses_must_be_loopback() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for host in ["0.0.0.0", "::"] {
        let options = OAuthCallbackServerOptions {
            host: Some(host.to_owned()),
            ..Default::default()
        };
        assert!(rt.block_on(OAuthCallbackServer::listen(options)).is_err());
    }
}

#[test]
fn provider_denial_consumes_state_and_returns_a_private_client_error() {
    let (sender, mut received) = oneshot::channel();
    let inner = CallbackInner {
        redirect_url: "http://127.0.0.1:4111/callback".to_owned(),
        base: Url::parse("http://127.0.0.1:4111/").expect("callback origin"),
        paths: vec!["/callback".to_owned()],
        render_page: None,
        pending: Mutex::new(HashMap::from([(
            "state".to_owned(),
            PendingCallback {
                sender,
                path: None,
                timer: Arc::new(CancellationToken::new()),
            },
        )])),
    };

    let reply = inner.handle("/callback?state=state&error=access_denied&error_description=Denied");
    assert_eq!(reply.status, 400);
    let head = reply.response_head(false);
    assert!(head.starts_with("HTTP/1.1 400 Bad Request"));
    assert!(head.contains("content-type: text/html; charset=utf-8"));
    assert!(head.contains("cache-control: no-store"));
    assert!(head.contains("pragma: no-cache"));
    assert!(head.contains("referrer-policy: no-referrer"));
    assert!(reply.body.contains("Authorization failed"));
    assert!(reply.body.contains("Denied"));
    assert!(reply.body.contains("start MCP sign-in again"));
    assert_eq!(
        received.try_recv().unwrap().unwrap_err().message(),
        "Denied"
    );

    let replay = inner.handle("/callback?code=abc&state=state");
    assert_eq!(replay.status, 400);
    assert!(replay.body.contains("Invalid or expired OAuth state"));
    assert_eq!(inner.handle("/unexpected").status, 404);
}

#[tokio::test]
async fn redirect_url_defaults_to_127_0_0_1_and_callback() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    assert!(server.redirect_url().starts_with("http://127.0.0.1:"));
    assert!(server.redirect_url().ends_with("/callback"));
    server.close().await.expect("close");
}

#[test]
fn manual_callback_checks_the_registered_query_and_hides_provider_input() {
    let expected = "http://127.0.0.1:4111/callback?profile=work";
    let parse = |query: &str| {
        parse_pasted_callback_url(
            &format!("http://localhost:4111/callback?{query}"),
            expected,
            "state-secret",
        )
    };
    assert!(parse("code=private-code&state=state-secret&profile=work").is_ok());
    for query in [
        "code=private-code&state=state-secret",
        "profile=work&code=private-code&state=state-secret&%73tate=state-secret",
        "profile=work&code=private-code&state=state-secret#fragment",
        "profile=work&error=server_error&error_description=state-secret+private-code&state=state-secret",
        "profile=work&code=private-code&error=access_denied&state=state-secret",
    ] {
        let error = parse(query).expect_err("invalid manual callback");
        let message = error.message();
        assert!(!message.contains("state-secret"));
        assert!(!message.contains("private-code"));
    }
}

#[tokio::test]
async fn closing_manual_input_keeps_the_callback_pending() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let (sender, receiver) = oneshot::channel();
    let wait = server
        .wait_for_callback_or_pasted("state", None, receiver)
        .expect("register callback");
    tokio::pin!(wait);
    drop(sender);
    assert!(futures::poll!(&mut wait).is_pending());
    let pasted = format!("{}?state=state&code=manual", server.redirect_url());
    server
        .submit_pasted_callback_url("state", &pasted)
        .expect("a second source can still complete sign-in");
    assert_eq!(wait.await.expect("receive callback").code, "manual");
    server.close().await.expect("close");
}

#[tokio::test]
async fn redirect_host_is_bracketed_when_it_contains_a_colon() {
    match std::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0)) {
        Ok(listener) => drop(listener),
        Err(error) if binding::address_family_unavailable(&error) => return,
        Err(error) => panic!("could not test IPv6 callback binding: {error}"),
    }
    for host in ["::1", "[::1]"] {
        let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions {
            host: Some(host.to_owned()),
            redirect_host: Some(host.to_owned()),
            ..OAuthCallbackServerOptions::default()
        })
        .await
        .expect("listen");
        let url = Url::parse(server.redirect_url()).expect("valid IPv6 redirect URL");
        assert_eq!(url.host_str(), Some("[::1]"));
        server.close().await.expect("close");
    }
}

#[tokio::test]
async fn a_duplicate_state_is_rejected_synchronously() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let _first = server.wait_for_callback("state", None).expect("first wait");
    let error = match server.wait_for_callback("state", None) {
        Ok(_) => panic!("duplicate state must fail"),
        Err(error) => error,
    };
    assert_eq!(error.message(), "OAuth state is already pending");
    server.close().await.expect("close");
}

#[tokio::test]
async fn close_rejects_pending_callbacks() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let pending = server.wait_for_callback("state", None).expect("wait");
    server.close().await.expect("close");
    let error = pending.await.expect_err("closed");
    assert_eq!(error.message(), "OAuth callback server closed");
}

#[tokio::test]
async fn the_timeout_rejects_the_callback() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions {
        timeout_ms: Some(20),
        ..OAuthCallbackServerOptions::default()
    })
    .await
    .expect("listen");
    let pending = server.wait_for_callback("state", None).expect("wait");
    let error = pending.await.expect_err("timed out");
    assert_eq!(error.message(), "OAuth callback timed out");
    // 超时后 pending 已删除：同一 state 可以重新等待。
    let again = server.wait_for_callback("state", None).expect("wait again");
    drop(again);
    server.close().await.expect("close");
}

#[tokio::test]
async fn binding_an_occupied_fixed_port_reports_context_and_next_steps() {
    let blocker = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("blocker");
    let address = blocker.local_addr().expect("address");
    let error = match OAuthCallbackServer::listen(OAuthCallbackServerOptions {
        port: Some(address.port()),
        redirect_host: Some("127.0.0.1".to_owned()),
        ..OAuthCallbackServerOptions::default()
    })
    .await
    {
        Ok(_) => panic!("binding an occupied registered port must fail"),
        Err(error) => error,
    };
    assert_eq!(error.name(), "Error");
    assert!(error.message().contains(&address.to_string()));
    assert!(error.message().contains("port already in use"));
    assert!(error.message().contains("retry sign-in"));
}

#[tokio::test]
async fn candidate_pool_skips_occupied_ports_and_advertises_the_live_listener() {
    let preferred = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("preferred blocker");
    let alternate = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("alternate blocker");
    let occupied = preferred.local_addr().unwrap().port();
    let also_occupied = alternate.local_addr().unwrap().port();
    let options = OAuthCallbackServerOptions {
        port: Some(occupied),
        redirect_host: Some("127.0.0.1".to_owned()),
        ..OAuthCallbackServerOptions::default()
    };

    let Err(error) =
        OAuthCallbackServer::listen_with_candidate_ports(options.clone(), &[also_occupied]).await
    else {
        panic!("all configured ports are occupied");
    };
    assert!(error.message().contains(&format!("127.0.0.1:{occupied}")));
    assert!(
        error
            .message()
            .contains(&format!("127.0.0.1:{also_occupied}"))
    );

    let server = OAuthCallbackServer::listen_with_candidate_ports(options, &[also_occupied, 0])
        .await
        .expect("bind the system-assigned candidate");
    let redirect = Url::parse(server.redirect_url()).expect("valid redirect");
    let port = redirect.port().expect("real port");
    assert_ne!(port, occupied);
    assert_ne!(port, also_occupied);

    let pending = server.wait_for_callback("candidate", None).expect("wait");
    let response = raw_exchange(
        &server,
        "GET /callback?code=abc&state=candidate HTTP/1.1\r\nHost: x\r\n\r\n",
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(pending.await.expect("callback").code, "abc");
    server.close().await.expect("close");
}

#[tokio::test]
async fn unavailable_ipv6_loopback_falls_back_to_ipv4() {
    use std::net::Ipv6Addr;

    let blocker = match std::net::TcpListener::bind((Ipv6Addr::LOCALHOST, 0)) {
        Ok(blocker) => Some(blocker),
        Err(error) if binding::address_family_unavailable(&error) => None,
        Err(error) => panic!("could not test IPv6 callback binding: {error}"),
    };
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions {
        host: Some("[::1]".to_owned()),
        port: blocker
            .as_ref()
            .map(|listener| listener.local_addr().expect("IPv6 socket").port()),
        ..OAuthCallbackServerOptions::default()
    })
    .await
    .expect("bind IPv4 loopback");
    let redirect = Url::parse(server.redirect_url()).expect("valid redirect");
    assert_eq!(redirect.host_str(), Some("127.0.0.1"));
    assert!(
        raw_exchange(&server, "GET /unknown HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .starts_with("HTTP/1.1 404 Not Found")
    );
    server.close().await.expect("close");
}

#[tokio::test]
async fn localhost_redirect_reserves_each_supported_family_on_the_same_port() {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    let (blocker, ipv6_available) = match std::net::TcpListener::bind((Ipv6Addr::LOCALHOST, 0)) {
        Ok(blocker) => (blocker, true),
        Err(error) if binding::address_family_unavailable(&error) => (
            std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("IPv4 blocker"),
            false,
        ),
        Err(error) => panic!("could not test IPv6 callback binding: {error}"),
    };
    let occupied = blocker.local_addr().expect("blocker address").port();
    let server = OAuthCallbackServer::listen_with_candidate_ports(
        OAuthCallbackServerOptions {
            port: Some(occupied),
            redirect_host: Some("localhost".to_owned()),
            ..OAuthCallbackServerOptions::default()
        },
        &[0],
    )
    .await
    .expect("find a port safely reachable via localhost");
    let redirect = Url::parse(server.redirect_url()).expect("valid redirect");
    assert_eq!(redirect.host_str(), Some("localhost"));
    let port = redirect.port().expect("callback port");
    assert_ne!(port, occupied);

    let mut ips = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
    if ipv6_available {
        ips.push(IpAddr::V6(Ipv6Addr::LOCALHOST));
    }
    for ip in ips {
        let response = raw_exchange_at(
            (ip, port),
            "GET /unknown HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 404 Not Found"));
    }
    server.close().await.expect("close");
}

#[tokio::test]
async fn the_second_close_reports_server_not_running() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    server.close().await.expect("first close");
    let error = server.close().await.expect_err("second close");
    assert_eq!(error.name(), "Error");
    assert!(
        error
            .message()
            .contains("callback listener has already stopped")
    );
    assert!(error.message().contains("Start MCP sign-in again"));
}

#[tokio::test]
async fn head_responses_have_no_content_length() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let pending = server.wait_for_callback("s1", None).expect("wait");
    let redirect = Url::parse(server.redirect_url()).expect("redirect URL");
    let mut stream = TcpStream::connect(("127.0.0.1", redirect.port().expect("port")))
        .await
        .expect("connect");
    let request = format!(
        "HEAD {}?code=abc&state=s1 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        redirect.path()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read response");
    let text = String::from_utf8_lossy(&response);
    let (head, body) = text.split_once("\r\n\r\n").expect("headers");
    assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
    let lower = head.to_ascii_lowercase();
    // Node 的 HEAD 响应既没有 content-length 也没有 transfer-encoding。
    assert!(!lower.contains("content-length"), "head: {head}");
    assert!(!lower.contains("transfer-encoding"), "head: {head}");
    assert!(body.is_empty(), "body: {body}");
    assert_eq!(pending.await.expect("callback").code, "abc");
    server.close().await.expect("close");
}

/// 原始 TCP 请求 → 完整响应文本（连接读到头）。
async fn raw_exchange(server: &OAuthCallbackServer, request: impl AsRef<[u8]>) -> String {
    let redirect = Url::parse(server.redirect_url()).expect("redirect URL");
    raw_exchange_at(("127.0.0.1", redirect.port().expect("port")), request).await
}

async fn raw_exchange_at(
    address: impl tokio::net::ToSocketAddrs,
    request: impl AsRef<[u8]>,
) -> String {
    let mut stream = TcpStream::connect(address).await.expect("connect");
    stream
        .write_all(request.as_ref())
        .await
        .expect("write request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read response");
    String::from_utf8_lossy(&response).into_owned()
}

fn path_of(server: &OAuthCallbackServer) -> String {
    Url::parse(server.redirect_url())
        .expect("redirect URL")
        .path()
        .to_owned()
}

/// 请求行/头里的非 UTF-8 字节按 latin1 解码（Node 的 HTTP parser 语义），连接照常回复。
#[tokio::test]
async fn non_utf8_request_bytes_are_decoded_as_latin1() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let path = path_of(&server);
    let pending = server
        .wait_for_callback("latin1", None)
        .expect("wait for callback");
    let mut request =
        format!("GET {path}?code=abc&state=latin1 HTTP/1.1\r\nHost: x\r\nX-Raw: ").into_bytes();
    request.extend_from_slice(&[0xff, 0xfe]);
    request.extend_from_slice(b"\r\n\r\n");
    let response = raw_exchange(&server, request).await;
    assert!(
        response.starts_with("HTTP/1.1 200 OK"),
        "response: {response}"
    );
    assert_eq!(pending.await.expect("callback").code, "abc");
    server.close().await.expect("close");
}

/// Node 26 实测：llhttp 不认识的方法 token → `400 Bad Request` + 空 body，handler 不执行。
#[tokio::test]
async fn unknown_method_tokens_get_the_node_parse_error() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let path = path_of(&server);
    for method in ["FOO", "get", "PRI", "DESCRIBE", "MYMETHOD", "CHECKIN"] {
        let state = format!("method-{method}");
        let pending = server
            .wait_for_callback(state.clone(), None)
            .expect("wait for callback");
        let response = raw_exchange(
            &server,
            &format!("{method} {path}?code=abc&state={state} HTTP/1.1\r\nHost: x\r\n\r\n"),
        )
        .await;
        assert_eq!(
            response, MALFORMED_RESPONSE,
            "method {method} must be rejected by the parser"
        );
        // handler 没有被调用：pending 仍未完成。
        assert!(
            tokio::time::timeout(Duration::from_millis(20), pending)
                .await
                .is_err(),
            "method {method} must not reach the handler"
        );
    }
    server.close().await.expect("close");
}

/// Node 的 server 没有 `connect` 监听器：`CONNECT` 直接关闭连接，不写响应、不调 handler。
#[tokio::test]
async fn connect_gets_no_response_and_never_reaches_the_handler() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let path = path_of(&server);
    let pending = server
        .wait_for_callback("connect-state", None)
        .expect("wait for callback");
    let response = raw_exchange(
        &server,
        &format!("CONNECT {path}?code=abc&state=connect-state HTTP/1.1\r\nHost: x\r\n\r\n"),
    )
    .await;
    assert_eq!(response, "");
    assert!(
        tokio::time::timeout(Duration::from_millis(20), pending)
            .await
            .is_err(),
        "CONNECT must not reach the handler"
    );
    server.close().await.expect("close");
}

/// 请求行形状的宽容度与 Node 26 实测一致。
#[tokio::test]
async fn request_line_shapes_match_llhttp() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let path = path_of(&server);

    // 合法：无版本号、方法后双空格、llhttp 认识的四个版本 token。
    for (index, line) in [
        format!("GET {path}?code=abc&state=shape-0"),
        format!("GET  {path}?code=abc&state=shape-1 HTTP/1.1"),
        format!("GET {path}?code=abc&state=shape-2 HTTP/2.0"),
        format!("PATCH {path}?code=abc&state=shape-3 HTTP/1.0"),
        format!("GET {path}?code=abc&state=shape-4 HTTP/0.9"),
        format!("QUERY {path}?code=abc&state=shape-5 HTTP/1.1"),
    ]
    .into_iter()
    .enumerate()
    {
        let state = format!("shape-{index}");
        let pending = server
            .wait_for_callback(state.clone(), None)
            .expect("wait for callback");
        let response = raw_exchange(&server, &format!("{line}\r\nHost: x\r\n\r\n")).await;
        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "request {line:?} must reach the handler: {response}"
        );
        assert_eq!(pending.await.expect("callback").code, "abc");
    }

    // 非法：行首空格、tab 分隔、版本后的多余 token、llhttp 不认识的版本 token。
    for (index, line) in [
        format!(" GET {path}?code=abc&state=bad-0 HTTP/1.1"),
        format!("GET\t{path}?code=abc&state=bad-1 HTTP/1.1"),
        format!("GET {path}?code=abc&state=bad-2 HTTP/1.1 extra"),
        format!("GET {path}?code=abc&state=bad-3 HTTP/3.0"),
        format!("GET {path}?code=abc&state=bad-4 HTTP/2"),
        format!("GET {path}?code=abc&state=bad-5 http/1.1"),
        format!("GET {path}?code=abc&state=bad-6&x=\u{80} HTTP/1.1"),
        format!("GET {path}?code=abc&state=bad-7&x=\u{7f} HTTP/1.1"),
    ]
    .into_iter()
    .enumerate()
    {
        let response = raw_exchange(&server, &format!("{line}\r\nHost: x\r\n\r\n")).await;
        assert_eq!(
            response, MALFORMED_RESPONSE,
            "request {index} must be rejected"
        );
    }
    server.close().await.expect("close");
}

/// Node 26 实测：非 CONNECT 的请求目标只能是 `/`、`*` 开头的 origin-form 或
/// `字母 scheme://…` 的 absolute-form；其余形式（`hello`、`1abc`、`a:b`、`http:/x`）是
/// llhttp 的解析错误（400 + 空 body），handler 不会被调用。
#[tokio::test]
async fn request_target_forms_match_llhttp() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");

    // 合法的目标都走到 handler：路径不在白名单 → 404 `Not found`。
    for (index, form) in [
        "/x",
        "*",
        "*x",
        "//x/y",
        "http://x/y",
        "httpx://x/y",
        "a://x",
    ]
    .into_iter()
    .enumerate()
    {
        let response =
            raw_exchange(&server, format!("GET {form} HTTP/1.1\r\nHost: x\r\n\r\n")).await;
        assert!(
            response.starts_with("HTTP/1.1 404 Not Found"),
            "target {index} ({form:?}) must reach the handler: {response}"
        );
        assert!(
            response.contains("Not found"),
            "target {index} ({form:?}) must be answered by the handler: {response}"
        );
    }

    // 非法目标：llhttp 解析错误。
    for (index, form) in [
        "hello", "1abc", "?x", "-x", "%2f", "a:b", "http:/x", "a+b://x", "a.b://x", "a1://x",
        "1a://x",
    ]
    .into_iter()
    .enumerate()
    {
        for version in ["HTTP/1.1", ""] {
            let line = format!("GET {form} {version}");
            let response =
                raw_exchange(&server, format!("{}\r\nHost: x\r\n\r\n", line.trim_end())).await;
            assert_eq!(
                response, MALFORMED_RESPONSE,
                "target {index} ({form:?}) must be rejected"
            );
        }
    }
    server.close().await.expect("close");
}

#[test]
fn long_callback_timeouts_saturate_at_the_upper_limit() {
    let max = crate::MAX_TIMER_DELAY_MS;
    assert_eq!(callback_timeout_ms(0), 1);
    assert_eq!(callback_timeout_ms(1), 1);
    assert_eq!(callback_timeout_ms(20), 20);
    assert_eq!(callback_timeout_ms(300_000), 300_000);
    assert_eq!(callback_timeout_ms(max), max);
    assert_eq!(callback_timeout_ms(max + 1), max);
    assert_eq!(callback_timeout_ms(u64::MAX), max);
}

/// Node 26 实测：只要收到请求的第一个字节，连接就算"在处理请求"，`close()` 要等它结束；
/// 一个字节都没收到的空闲连接才被直接关闭。
#[tokio::test]
async fn close_waits_for_a_connection_that_only_started_its_request_line() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let path = path_of(&server);
    let port = Url::parse(server.redirect_url())
        .expect("redirect URL")
        .port()
        .expect("port");

    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    // 只发请求行的前半段（还没有换行）。
    let (head, tail) = path.split_at(path.len() / 2);
    stream
        .write_all(format!("GET {head}").as_bytes())
        .await
        .expect("partial request line");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let close = tokio::spawn(async move { server.close().await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !close.is_finished(),
        "close must wait for a started request line"
    );

    // 补完请求：pending 已被 close() 清空，得到 400；随后 close() 返回。
    stream
        .write_all(format!("{tail}?code=abc&state=late HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
        .await
        .expect("finish request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read response");
    let text = String::from_utf8_lossy(&response);
    assert!(
        text.starts_with("HTTP/1.1 400 Bad Request"),
        "response: {text}"
    );
    assert!(
        text.contains("Invalid or expired OAuth state"),
        "response: {text}"
    );
    close.await.expect("close task").expect("close");
}

/// Node 19+ 的 `server.close()`：关闭空闲连接，等已经收到部分请求的连接把请求处理完。
#[tokio::test]
async fn close_closes_idle_connections_and_waits_for_in_flight_ones() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let path = path_of(&server);
    let port = Url::parse(server.redirect_url())
        .expect("redirect URL")
        .port()
        .expect("port");

    let mut idle = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("idle connect");
    let mut in_flight = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("in-flight connect");
    // 只发请求行 + 一部分头：连接已经"在处理请求"，close() 要等它结束。
    in_flight
        .write_all(format!("GET {path}?code=abc&state=closed HTTP/1.1\r\nHost: x\r\n").as_bytes())
        .await
        .expect("partial request");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let close = tokio::spawn(async move { server.close().await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !close.is_finished(),
        "close must wait for the in-flight request"
    );

    // 空闲连接被 close() 关掉（读到 EOF 或连接错误，而不是超时）。
    let mut byte = [0u8; 1];
    let idle_read = tokio::time::timeout(Duration::from_secs(1), idle.read(&mut byte)).await;
    match idle_read {
        Ok(Ok(0)) | Ok(Err(_)) => {}
        other => panic!("idle connection must be closed by close(): {other:?}"),
    }

    // 完成在途请求：pending 已被 close() 清空，得到 400；随后 close() 返回。
    in_flight.write_all(b"\r\n").await.expect("finish request");
    let mut response = Vec::new();
    in_flight
        .read_to_end(&mut response)
        .await
        .expect("read response");
    let text = String::from_utf8_lossy(&response);
    assert!(
        text.starts_with("HTTP/1.1 400 Bad Request"),
        "response: {text}"
    );
    assert!(
        text.contains("Invalid or expired OAuth state"),
        "response: {text}"
    );
    close.await.expect("close task").expect("close");
}
