use std::time::Duration;

use serde_json::Value;

use crate::auth_provider::FetchResponse;
use crate::transports::DEFAULT_MAX_MESSAGE_BYTES;

use super::http::{
    content_type, describe_http_failure, insufficient_scope_challenge, needs_authorization,
    utf16_len,
};
use super::sse::parse_sse_retry;
use super::streams::reconnect_wait;
use super::utf8::Utf8Decoder;
use super::{
    DEFAULT_RECONNECT_INITIAL_DELAY_MS, DEFAULT_RECONNECT_MAX_DELAY_MS,
    DEFAULT_RECONNECT_MAX_RETRIES, ERROR_MESSAGE_BODY_CHARS, MAX_ERROR_BODY_BYTES,
    StreamableHttpReconnectOptions, StreamableHttpTransport, StreamableHttpTransportOptions,
};

#[test]
fn invalid_urls_fail_during_construction_with_configuration_guidance() {
    for bad in [
        "not a url",
        "",
        "http://",
        "://x",
        "example.com/mcp",
        "https:example.com",
        "https:///example.com",
        r"https://example.com\@other.example/mcp",
        "https://example.\tcom/mcp",
        "https://example.com:65536/mcp",
        "https://[::1/mcp",
        "ftp://example.com/mcp",
        "file:///tmp/mcp",
    ] {
        let error = StreamableHttpTransport::new(StreamableHttpTransportOptions {
            url: bad.to_owned(),
            ..StreamableHttpTransportOptions::default()
        })
        .expect_err("must fail");
        assert_eq!(error.name(), "TypeError", "{bad:?}");
        assert!(error.message().contains("Invalid URL"), "{bad:?}");
        assert!(error.message().contains("https://"), "{bad:?}");
        assert!(error.message().contains("endpoint"), "{bad:?}");
    }
}

#[test]
fn url_diagnostics_show_bare_hosts_without_echoing_secrets() {
    let error_for = |url: &str| {
        StreamableHttpTransport::new(StreamableHttpTransportOptions {
            url: url.to_owned(),
            ..StreamableHttpTransportOptions::default()
        })
        .expect_err("invalid URL")
    };
    assert!(error_for("example.com").message().contains("example.com"));
    for invalid in [
        "ftp://myuser:mysecret@example.com/path?token=secretquery#secretfragment",
        "https://myuser:mysecret@example.com:wrong/path?token=secretquery#secretfragment",
        "example.com/path?token=secretquery#secretfragment",
    ] {
        let message = error_for(invalid).message();
        for secret in ["myuser", "mysecret", "secretquery", "secretfragment"] {
            assert!(!message.contains(secret), "{message}");
        }
    }
}

#[test]
fn valid_http_endpoints_preserve_path_query_and_ip_literal() {
    for (url, expected) in [
        ("https://example.com/mcp?a=b", "https://example.com/mcp?a=b"),
        ("http://127.0.0.1:8080/mcp", "http://127.0.0.1:8080/mcp"),
        ("HTTP://[::1]:8080/mcp", "http://[::1]:8080/mcp"),
    ] {
        let transport = StreamableHttpTransport::new(StreamableHttpTransportOptions {
            url: url.to_owned(),
            ..StreamableHttpTransportOptions::default()
        })
        .expect("valid URL");
        assert_eq!(transport.url().as_str(), expected);
    }
}

/// `/^\d+$/`：`+5`、`5.0`、` 5`、`-5`、空串都不接受；`007` 是 7；超长数字串是 `Infinity`
/// （§30.28）。不能用 `str::parse::<u64>()`（它接受前导 `+`）。
#[test]
fn retry_field_accepts_only_ascii_digits() {
    assert_eq!(parse_sse_retry("5"), Some(5.0));
    assert_eq!(parse_sse_retry("007"), Some(7.0));
    assert_eq!(parse_sse_retry("0"), Some(0.0));
    assert_eq!(parse_sse_retry("+5"), None);
    assert_eq!(parse_sse_retry("5.0"), None);
    assert_eq!(parse_sse_retry(" 5"), None);
    assert_eq!(parse_sse_retry("-5"), None);
    assert_eq!(parse_sse_retry(""), None);
    assert_eq!(parse_sse_retry("1x"), None);
    // Unicode 数字（`\d` 在 JS 里是 ASCII-only）。
    assert_eq!(parse_sse_retry("٥"), None);
    assert!(parse_sse_retry(&"9".repeat(400)).is_some_and(f64::is_infinite));
}

#[test]
fn reconnect_wait_clamps_delays() {
    for delay in [0.0, -5.0, f64::NAN, 1.0] {
        assert_eq!(reconnect_wait(delay), Duration::from_millis(100));
    }
    for delay in [60_001.0, 2_147_483_648.0, f64::INFINITY] {
        assert_eq!(reconnect_wait(delay), Duration::from_secs(60));
    }
    assert_eq!(reconnect_wait(205.7), Duration::from_millis(205));
}

/// `describeHttpFailure`：`text.trim()`，超过 500 个 UTF-16 单元时 497 + `...`；
/// 空 body 时没有 `: ` 后缀（§17.2、§30.13）。
#[test]
fn describe_http_failure_truncates_at_utf16_boundaries() {
    assert_eq!(
        describe_http_failure(400, ""),
        "MCP HTTP request failed with status 400"
    );
    assert_eq!(
        describe_http_failure(400, "  \n "),
        "MCP HTTP request failed with status 400"
    );
    assert_eq!(
        describe_http_failure(500, "  boom  "),
        "MCP HTTP request failed with status 500: boom"
    );
    let long = "a".repeat(600);
    let message = describe_http_failure(500, &long);
    assert_eq!(
        message,
        format!(
            "MCP HTTP request failed with status 500: {}...",
            "a".repeat(497)
        )
    );
    // UTF-16 计数：一个 emoji 是 2 个代码单元；截断点落在代理对中间时补 U+FFFD。
    let emoji = "😀".repeat(300); // 600 个代码单元
    let message = describe_http_failure(500, &emoji);
    let snippet = message
        .strip_prefix("MCP HTTP request failed with status 500: ")
        .expect("prefix")
        .strip_suffix("...")
        .expect("suffix");
    assert_eq!(utf16_len(snippet), 497);
    // 497 是奇数 → 最后一个 emoji 被切开，JS 留下孤立代理项（编码成 U+FFFD）。
    assert!(snippet.ends_with('\u{fffd}'), "{snippet:?}");
}

/// `needsAuthorization` 的正则（§17.2 / §27 的实测向量）。
#[test]
fn needs_authorization_matches_the_insufficient_scope_challenge() {
    fn response(status: u16, challenge: Option<&str>) -> FetchResponse {
        let mut headers = http::HeaderMap::new();
        if let Some(challenge) = challenge {
            headers.insert(
                "www-authenticate",
                http::HeaderValue::from_str(challenge).expect("header"),
            );
        }
        FetchResponse::from_bytes(status, headers, Vec::new())
    }
    assert!(needs_authorization(&response(401, None)));
    assert!(!needs_authorization(&response(403, None)));
    assert!(!needs_authorization(&response(403, Some("Bearer"))));
    assert!(needs_authorization(&response(
        403,
        Some("Bearer error=\"insufficient_scope\", scope=\"admin\"")
    )));
    assert!(needs_authorization(&response(
        403,
        Some("Bearer,error=\"insufficient_scope\"")
    )));
    assert!(needs_authorization(&response(
        403,
        Some("Bearer error=insufficient_scope")
    )));
    // 无尾边界：`error=insufficient_scopeX` 也匹配。
    assert!(needs_authorization(&response(
        403,
        Some("Bearer error=insufficient_scopeX")
    )));
    // 前边界：`xerror=` 不匹配；`=` 旁有空格不匹配；大小写不敏感。
    assert!(!needs_authorization(&response(
        403,
        Some("Bearer xerror=\"insufficient_scope\"")
    )));
    assert!(!needs_authorization(&response(
        403,
        Some("Bearer error = \"insufficient_scope\"")
    )));
    assert!(needs_authorization(&response(
        403,
        Some("BEARER ERROR=\"INSUFFICIENT_SCOPE\"")
    )));
    assert!(!needs_authorization(&response(500, Some("Bearer"))));
}

/// 回归：评审 finding #5（minor）。JS 的 `\s` 不含 U+0085（NEL），Rust `regex` 的 `\s` 含它。
///
/// header 值按 latin1 解码，所以服务器发裸 0x85 字节时应用看到的是 `"\u{85}"`——可观测：
/// TS 不匹配（不重试），Rust 原来会匹配（多一次授权往返）。反方向（U+FEFF）按 §17.2 的
/// 说明不可达（头字节 > 0x7F 逐个变成 latin1 码位，UTF-8 BOM 会变成三个码位），但仍按 JS
/// 的集合处理。
#[test]
fn needs_authorization_uses_javascript_whitespace_for_the_challenge_boundary() {
    fn response(status: u16, challenge: Option<&str>) -> FetchResponse {
        let mut headers = http::HeaderMap::new();
        if let Some(challenge) = challenge {
            headers.insert(
                "www-authenticate",
                http::HeaderValue::from_bytes(challenge.as_bytes()).expect("header"),
            );
        }
        FetchResponse::from_bytes(status, headers, Vec::new())
    }
    // U+0085（NEL）：Rust 的 `\s` 会匹配，JS 不会（Node 26 实测
    // `/(?:^|[\s,])error="?insufficient_scope"?/i.test("Bearer\u0085error=…") === false`）。
    // 裸 0x85 字节经 latin1 解码就是 U+0085，所以这条走 `needs_authorization` 的完整路径。
    assert!(!needs_authorization(&response(
        403,
        Some("Bearer\u{85}error=\"insufficient_scope\"")
    )));
    // U+FEFF：JS 的 `\s` 含它，Rust 的 `\s` 不含。头字节走不到这个码位（`EF BB BF` 经
    // latin1 变成三个码位），因此直接测正则本身。
    assert!(insufficient_scope_challenge(
        "Bearer\u{feff}error=\"insufficient_scope\""
    ));
    assert!(!insufficient_scope_challenge(
        "Bearer\u{feff}xerror=\"insufficient_scope\""
    ));
    // JS `\s` 的完整集合（Node 26 实测）都要匹配。
    for whitespace in [
        '\t', '\n', '\u{0b}', '\u{0c}', '\r', ' ', '\u{a0}', '\u{1680}', '\u{2000}', '\u{200a}',
        '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}', '\u{3000}', '\u{feff}',
    ] {
        assert!(
            insufficient_scope_challenge(&format!(
                "Bearer{whitespace}error=\"insufficient_scope\""
            )),
            "U+{:04X} must match",
            whitespace as u32
        );
    }
    // 不是 `\s` 的：Rust 的 `char::is_whitespace` 会把 U+0085 当空白，JS 不会；
    // U+180E/U+200B 两边都不算。
    for not_whitespace in ['\u{85}', '\u{180e}', '\u{200b}', '\u{1c}'] {
        assert!(
            !insufficient_scope_challenge(&format!(
                "Bearer{not_whitespace}error=\"insufficient_scope\""
            )),
            "U+{:04X} must not match",
            not_whitespace as u32
        );
    }
}

/// 回归：评审 finding #2（major）。`contentType()` 的 `trim()`/`toLowerCase()` 必须是 JS 的。
///
/// 向量来自 `tests/fixtures/decoder_vectors.json` 的 `ctVectors`（node 26 上用
/// `raw.split(";", 1)[0].trim().toLowerCase()` 生成）。
#[test]
fn content_type_uses_javascript_trim_and_lowercase() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/decoder_vectors.json"))
            .expect("fixture");
    let cases = fixture["ctVectors"].as_array().expect("ctVectors");
    for case in cases {
        let bytes: Vec<u8> = case["bytes"]
            .as_array()
            .expect("bytes")
            .iter()
            .map(|byte| byte.as_u64().expect("byte") as u8)
            .collect();
        // fixture 里是头值的**线上字节**；`header_joined` 按 latin1 逐个解码。
        let raw: String = bytes.iter().map(|byte| char::from(*byte)).collect();
        let mut headers = http::HeaderMap::new();
        headers.insert(
            "content-type",
            http::HeaderValue::from_bytes(&bytes).expect("header"),
        );
        let response = FetchResponse::from_bytes(200, headers, Vec::new());
        assert_eq!(
            content_type(&response).as_deref(),
            case["type"].as_str(),
            "raw {raw:?}"
        );
    }
    // 裸 0x85（NEL）：JS 的 `trim()` 不剥它，因此不等于 `text/event-stream`。
    let mut headers = http::HeaderMap::new();
    headers.insert(
        "content-type",
        http::HeaderValue::from_bytes(b"text/event-stream\x85").expect("header"),
    );
    assert_eq!(
        content_type(&FetchResponse::from_bytes(200, headers, Vec::new())).as_deref(),
        Some("text/event-stream\u{85}"),
        "NEL must survive the trim (JS: String.prototype.trim excludes U+0085)"
    );
    // U+FEFF：JS 的 `trim()` 剥它，但头值经 latin1 解码时**到不了**这个码位——UTF-8 的
    // BOM 字节 `EF BB BF` 会变成三个 latin1 字符 `ï»¿`，JS 也不会剥（Node 26 实测
    // `"text/event-streamï»¿".trim()` 不变）。这一方向不可达，只保留记录。
    let mut headers = http::HeaderMap::new();
    headers.insert(
        "content-type",
        http::HeaderValue::from_bytes(b"text/event-stream\xEF\xBB\xBF").expect("header"),
    );
    assert_eq!(
        content_type(&FetchResponse::from_bytes(200, headers, Vec::new())).as_deref(),
        Some("text/event-stream\u{ef}\u{bb}\u{bf}")
    );
    // U+FEFF 本身（若直接给出该码位）会被剥掉：`js_trim` 的集合与 JS 一致。
    assert_eq!(
        kiana_json::js_string::js_trim("text/event-stream\u{feff}"),
        "text/event-stream"
    );
    // 没有 content-type → `undefined`。
    assert_eq!(
        content_type(&FetchResponse::from_bytes(
            200,
            http::HeaderMap::new(),
            Vec::new()
        )),
        None
    );
}

/// 回归：评审 finding #3（minor）。Node 的 `TextDecoder` 在一个**补齐跨 chunk 多字节序列**
/// 的调用里会连带丢掉紧跟其后的 BOM，朴素实现会保留它。
///
/// 向量来自 `tests/fixtures/decoder_vectors.json` 的 `decoderVectors`（node 26 上按调用序列
/// 记录 `decode(chunk, {stream:true})` 的返回值，最后一格是 `decode()`）。
#[test]
fn utf8_decoder_matches_the_node_chunk_and_bom_rules() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/decoder_vectors.json"))
            .expect("fixture");
    let cases = fixture["decoderVectors"]
        .as_array()
        .expect("decoderVectors");
    assert!(cases.len() >= 30);
    for case in cases {
        let chunks: Vec<Vec<u8>> = case["chunks"]
            .as_array()
            .expect("chunks")
            .iter()
            .map(|chunk| {
                chunk
                    .as_array()
                    .expect("chunk")
                    .iter()
                    .map(|byte| byte.as_u64().expect("byte") as u8)
                    .collect()
            })
            .collect();
        let expected: Vec<&str> = case["perCall"]
            .as_array()
            .expect("perCall")
            .iter()
            .map(|text| text.as_str().expect("text"))
            .collect();
        let mut decoder = Utf8Decoder::new();
        let mut actual: Vec<String> = chunks.iter().map(|chunk| decoder.decode(chunk)).collect();
        actual.push(decoder.finish());
        assert_eq!(actual, expected, "chunks {chunks:?}");
    }
}

/// 流式 UTF-8 解码：跨 chunk 的多字节序列、非法字节、流首 BOM（§21 的 TextDecoder 映射）。
#[test]
fn utf8_decoder_matches_text_decoder() {
    let mut decoder = Utf8Decoder::new();
    // "café" 的 é 是 2 字节，拆在中间。
    let bytes = "data: café\n\n".as_bytes();
    let split = bytes.iter().position(|byte| *byte == 0xc3).expect("é") + 1;
    let first = decoder.decode(&bytes[..split]);
    let second = decoder.decode(&bytes[split..]);
    assert_eq!(format!("{first}{second}"), "data: café\n\n");
    // 非法字节 → U+FFFD。
    let mut decoder = Utf8Decoder::new();
    assert_eq!(decoder.decode(&[0x61, 0xff, 0x62]), "a\u{fffd}b");
    // 流首 BOM 被剥掉；后续 chunk 里的 U+FEFF 保留。
    let mut decoder = Utf8Decoder::new();
    assert_eq!(decoder.decode("\u{feff}a".as_bytes()), "a");
    assert_eq!(decoder.decode("\u{feff}b".as_bytes()), "\u{feff}b");
    // EOF 时未完成的多字节序列按替换处理。
    let mut decoder = Utf8Decoder::new();
    assert_eq!(decoder.decode(&[0xe4, 0xb8]), "");
    assert_eq!(decoder.finish(), "\u{fffd}");
}

#[test]
fn reconnect_delay_clamps_server_hints_and_exponential_backoff() {
    let transport = StreamableHttpTransport::new(StreamableHttpTransportOptions {
        url: "http://127.0.0.1:1/mcp".to_owned(),
        ..StreamableHttpTransportOptions::default()
    })
    .expect("transport");
    let inner = &transport.inner;
    assert_eq!(inner.reconnect_delay(0, None), Duration::from_secs(1));
    assert_eq!(inner.reconnect_delay(1, None), Duration::from_secs(2));
    assert_eq!(
        inner.reconnect_delay(5, None),
        Duration::from_secs(30),
        "clamped by maxDelay"
    );
    assert_eq!(
        inner.reconnect_delay(3, Some(7.0)),
        Duration::from_millis(100)
    );
    assert_eq!(inner.reconnect_delay(200, None), Duration::from_secs(30));

    let tuned = StreamableHttpTransport::new(StreamableHttpTransportOptions {
        url: "http://127.0.0.1:1/mcp".to_owned(),
        reconnect: Some(StreamableHttpReconnectOptions {
            initial_delay_ms: Some(100),
            max_delay_ms: Some(500),
            max_retries: Some(2),
        }),
        ..StreamableHttpTransportOptions::default()
    })
    .expect("transport");
    assert_eq!(
        tuned.inner.reconnect_delay(0, None),
        Duration::from_millis(100)
    );
    assert_eq!(
        tuned.inner.reconnect_delay(1, None),
        Duration::from_millis(200)
    );
    assert_eq!(
        tuned.inner.reconnect_delay(2, None),
        Duration::from_millis(400)
    );
    assert_eq!(
        tuned.inner.reconnect_delay(3, None),
        Duration::from_millis(500)
    );
    assert_eq!(tuned.inner.max_retries(), 2);
    assert_eq!(tuned.inner.max_delay(), 500.0);
}

/// `tests/fixtures/utf8_vectors.json`：由
/// `/home/ctyun/kiana-work/scratch/kiana-mcp__transports-http/utf8_vectors.mjs` 在 node 26 上用
/// `new TextDecoder()` 生成（含流式两段解码）。覆盖非法字节、过长编码、代理区编码、被截断的
/// 序列、BOM 与跨 chunk 拆分的多字节字符。
#[test]
fn utf8_decoder_matches_text_decoder_on_generated_vectors() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../tests/fixtures/utf8_vectors.json"))
            .expect("fixture");
    assert!(cases.len() >= 36);
    for case in cases {
        let bytes: Vec<u8> = case["bytes"]
            .as_array()
            .expect("bytes")
            .iter()
            .map(|byte| byte.as_u64().expect("byte") as u8)
            .collect();
        let expected = case["text"].as_str().expect("text");
        let actual = match case.get("split").and_then(Value::as_u64) {
            Some(split) => {
                let split = split as usize;
                let mut decoder = Utf8Decoder::new();
                let mut text = decoder.decode(&bytes[..split]);
                text.push_str(&decoder.decode(&bytes[split..]));
                text.push_str(&decoder.finish());
                text
            }
            None => {
                let mut decoder = Utf8Decoder::new();
                let mut text = decoder.decode(&bytes);
                text.push_str(&decoder.finish());
                text
            }
        };
        assert_eq!(
            actual,
            expected,
            "bytes {bytes:?} split {:?}",
            case.get("split")
        );
    }
}

/// 常量的公开值（§17）。
#[test]
fn transport_constants_match_the_typescript_source() {
    assert_eq!(MAX_ERROR_BODY_BYTES, 8 * 1024);
    assert_eq!(ERROR_MESSAGE_BODY_CHARS, 500);
    assert_eq!(DEFAULT_RECONNECT_INITIAL_DELAY_MS, 1_000);
    assert_eq!(DEFAULT_RECONNECT_MAX_DELAY_MS, 30_000);
    assert_eq!(DEFAULT_RECONNECT_MAX_RETRIES, 5);
    assert_eq!(DEFAULT_MAX_MESSAGE_BYTES, 16 * 1024 * 1024);
}
