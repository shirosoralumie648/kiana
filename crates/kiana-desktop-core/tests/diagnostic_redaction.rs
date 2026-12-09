use kiana_desktop_core::{RedactionSummary, redact, redact_with_summary};

#[test]
fn redacts_required_categories_and_combines_counts() {
    let input = concat!(
        "sk-test-openai sk-ant-test-anthropic AIzaTestGoogle ghp_testgithub github_pat_testfine\n",
        "bEaReR\tfake.opaque-bearer KSH:fake-handle:nonce\n",
        "http://proxy-user:proxy-pass@proxy.example:8080/path ",
        "socks5h://second-user:pass%40word@[::1]:9090\n",
        "KIANA_HOST_TOKEN=opaque-host KIANA_MCP_TEST='opaque mcp value'\n",
        "/home/example-linux/work /Users/example-mac/work c:\\uSeRs\\example-win\\work\n",
        "caller-secret visible\r\n",
    );
    let (output, summary) = redact_with_summary(input, &["caller-secret"]);

    assert_eq!(
        output,
        concat!(
            "[redacted] [redacted] [redacted] [redacted] [redacted]\n",
            "[redacted] [redacted]\n",
            "http://[redacted]@proxy.example:8080/path socks5h://[redacted]@[::1]:9090\n",
            "KIANA_HOST_TOKEN=[redacted] KIANA_MCP_TEST='[redacted]'\n",
            "~/work ~/work ~\\work\n",
            "[redacted] visible\n",
        )
    );
    assert_eq!(
        summary,
        RedactionSummary {
            api_keys: 5,
            bearer_tokens: 1,
            secret_handles: 1,
            proxy_credentials: 2,
            environment_secrets: 2,
            home_paths: 3,
            other_credentials: 1,
        }
    );
    let mut merged = RedactionSummary::default();
    merged.merge(summary);
    merged.merge(summary);
    assert_eq!(merged.total(), 30);
    assert_eq!(merged.categories(), 7);
}

#[test]
fn redacts_structured_and_escaped_log_text() {
    let input = concat!(
        r#"{"KIANA_MCP_TEST":"opaque \"quoted\" value","path":"C:\\Users\\Jane Doe\\work", "keep":true}"#,
        "\n",
        r#"{"message":"nested env \"KIANA_MCP_TEST\":\"opaque nested value\" path D:\\uSeRs\\example\\work"}"#,
    );
    let (output, summary) = redact_with_summary(input, &[]);
    let mut lines = output.lines();
    let first: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(first["KIANA_MCP_TEST"], "[redacted]");
    assert_eq!(first["path"], r"~\work");
    assert_eq!(first["keep"], true);
    let second: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(
        second["message"],
        r#"nested env "KIANA_MCP_TEST":"[redacted]" path ~\work"#
    );
    assert_eq!(summary.environment_secrets, 2);
    assert_eq!(summary.home_paths, 2);
    assert_eq!(summary.total(), 4);
}

#[test]
fn matches_explicit_secrets_in_plaintext_and_when_json_escaped() {
    let (output, summary) = redact_with_summary(
        "prefix opaque\nsecret suffix\nopaque\\nsecret here",
        &["opaque\nsecret"],
    );

    assert_eq!(output, "prefix [redacted] suffix\n[redacted] here");
    assert_eq!(summary.other_credentials, 2);
    assert_eq!(redact("line one\nline two", &[]), "line one line two");
}

#[test]
fn protects_camel_case_api_key_fields_and_quoted_home_components() {
    let input = concat!(
        r#"{"apiKey":"opaque key value"}"#,
        "\napiKey=sk-AnotherFixture\n",
        r#""/home/Example User/work" /home/example-user，kept C:\Users\O'Connor, Jane\work"#,
    );
    let (output, summary) = redact_with_summary(input, &[]);
    assert_eq!(
        output,
        concat!(
            r#"{"apiKey":"[redacted]"}"#,
            "\napiKey=[redacted]\n",
            r#""~/work" ~，kept ~\work"#,
        )
    );
    assert_eq!(summary.api_keys, 1);
    assert_eq!(summary.other_credentials, 1);
    assert_eq!(summary.home_paths, 3);
}

#[test]
fn redacts_oauth_camel_case_headers_json_escaped_proxies_and_custom_homes() {
    let payload = concat!(
        r#"{"accessToken":"FAKE_ACCESS_SECRET_999","x-api-key":"FAKE_ANTHROPIC_KEY_888","api_key":"FAKE_SNAKE_KEY_777"}"#,
        "\n",
        r#"{"refreshToken":"FAKE_REFRESH_1","clientSecret":"FAKE_CLIENT_2","idToken":"FAKE_ID_3","sessionToken":"FAKE_SESSION_4","privateKey":"FAKE_PRIV_5"}"#,
        "\nX-Goog-Api-Key: FAKE_GOOG_6\nProxy-Authorization: Basic RkFLRV9QUk9YWTpTRUNSRVQ=\n",
        r#"{"url":"https:\/\/escaped_user:escaped_pass@proxy.internal:8080\/api"}"#,
        "\n/srv/custom-user/project/file.rs C:\\CustomHome\\project\\file.rs",
    );
    let (output, summary) = kiana_desktop_core::redact::redact_with_homes(
        payload,
        &[],
        &["/srv/custom-user", r"C:\CustomHome"],
    );
    for secret in [
        "FAKE_ACCESS_SECRET_999",
        "FAKE_ANTHROPIC_KEY_888",
        "FAKE_SNAKE_KEY_777",
        "FAKE_REFRESH_1",
        "FAKE_CLIENT_2",
        "FAKE_ID_3",
        "FAKE_SESSION_4",
        "FAKE_PRIV_5",
        "FAKE_GOOG_6",
        "RkFLRV9QUk9YWTpTRUNSRVQ=",
        "escaped_user",
        "escaped_pass",
        "/srv/custom-user",
        r"C:\CustomHome",
    ] {
        assert!(!output.contains(secret), "leaked {secret} in {output}");
    }
    let first: serde_json::Value = serde_json::from_str(output.lines().next().unwrap()).unwrap();
    assert_eq!(first["accessToken"], "[redacted]");
    assert_eq!(first["x-api-key"], "[redacted]");
    assert_eq!(first["api_key"], "[redacted]");
    assert!(output.contains("~/project/file.rs"));
    assert!(output.contains(r"~\project\file.rs"));
    assert_eq!(summary.proxy_credentials, 1);
    assert_eq!(summary.home_paths, 2);
}
