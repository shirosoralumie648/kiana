use super::*;

#[test]
fn formats_user_agents() {
    let runtime = runtime_description();
    let expected = match runtime.as_deref() {
        Some(runtime) => format!(
            "kiana/{KIANA_AI_VERSION} ({}; {runtime}; {})",
            node_platform(),
            node_arch()
        ),
        None => format!("kiana/{KIANA_AI_VERSION} (browser)"),
    };
    assert_eq!(format_user_agent(None), expected);
    assert_eq!(
        format_user_agent(Some(&ClientIdentity {
            version: Some("9.9.9".into()),
            ..Default::default()
        })),
        expected.replace(KIANA_AI_VERSION, "9.9.9")
    );
    assert_eq!(
        format_user_agent(Some(&ClientIdentity {
            user_agent: Some(UserAgentMode::Short("short".into())),
            version: Some("9.9.9".into()),
            ..Default::default()
        })),
        "kiana"
    );
    assert_eq!(
        format_user_agent(Some(&ClientIdentity {
            user_agent: Some(UserAgentMode::Custom {
                custom: "acme/1.0".into()
            }),
            ..Default::default()
        })),
        "acme/1.0"
    );
}

#[test]
fn browser_user_agent_when_no_runtime_is_available() {
    assert_eq!(
        format_user_agent_with_runtime(None, None),
        format!("kiana/{KIANA_AI_VERSION} (browser)")
    );
    assert_eq!(
        format_user_agent_with_runtime(None, Some("node/v22.19.0")),
        format!(
            "kiana/{KIANA_AI_VERSION} ({}; node/v22.19.0; {})",
            node_platform(),
            node_arch()
        )
    );
}

#[test]
fn capitalizes_only_the_first_code_unit() {
    assert_eq!(capitalize_first(""), "");
    assert_eq!(capitalize_first("acme"), "Acme");
    assert_eq!(capitalize_first("Kiana"), "Kiana");
    // TS: "😀".charAt(0) 是高代理项，toUpperCase 不变，与 slice(1) 拼回原字符。
    assert_eq!(capitalize_first("😀acme"), "😀acme");
    assert_eq!(capitalize_first("élan"), "Élan");
}

#[test]
fn merges_identities_field_by_field() {
    assert!(merge_client_identity([None, None]).is_none());
    let merged = merge_client_identity([
        Some(ClientIdentity {
            attribution: Some(Some(KIANA_ATTRIBUTION.clone())),
            user_agent: Some(UserAgentMode::Short("short".into())),
            version: None,
        }),
        Some(ClientIdentity {
            attribution: None,
            user_agent: None,
            version: Some("1.0.0".into()),
        }),
    ])
    .unwrap();
    assert_eq!(
        merged.user_agent,
        Some(UserAgentMode::Short("short".into()))
    );
    assert_eq!(merged.attribution, Some(Some(KIANA_ATTRIBUTION.clone())));
    assert_eq!(merged.version.as_deref(), Some("1.0.0"));
    let cleared = merge_client_identity([
        Some(ClientIdentity {
            attribution: Some(Some(KIANA_ATTRIBUTION.clone())),
            ..Default::default()
        }),
        Some(ClientIdentity {
            attribution: Some(None),
            ..Default::default()
        }),
    ])
    .unwrap();
    assert_eq!(cleared.attribution, Some(None));
}

#[test]
fn attribute_headers_follow_provider_priority() {
    let openrouter = ClientIdentityTarget::new("openrouter", "https://openrouter.ai/api/v1");
    let identity = ClientIdentity {
        attribution: Some(Some(KIANA_ATTRIBUTION.clone())),
        ..Default::default()
    };
    let headers = get_attribution_headers(&openrouter, Some(&identity));
    assert_eq!(
        headers.get("HTTP-Referer").cloned().flatten().as_deref(),
        Some("https://kiana.dev")
    );
    assert_eq!(
        headers
            .get("X-OpenRouter-Categories")
            .cloned()
            .flatten()
            .as_deref(),
        Some("cli-agent")
    );
    let nvidia = ClientIdentityTarget::new("nvidia", "https://example.test/v1");
    assert_eq!(
        get_attribution_headers(&nvidia, Some(&identity))
            .get("X-BILLING-INVOKE-ORIGIN")
            .cloned()
            .flatten()
            .as_deref(),
        Some("Kiana")
    );
    let custom = ClientIdentityTarget::new("custom", "https://example.test/v1");
    assert!(get_attribution_headers(&custom, Some(&identity)).is_empty());
    assert!(get_attribution_headers(&openrouter, None).is_empty());
}

#[test]
fn identity_headers_put_user_agent_first() {
    let target = ClientIdentityTarget::new("openrouter", "https://openrouter.ai/api/v1");
    let identity = ClientIdentity {
        attribution: Some(Some(KIANA_ATTRIBUTION.clone())),
        user_agent: Some(UserAgentMode::Short("short".into())),
        ..Default::default()
    };
    let headers = get_identity_headers(&target, Some(&identity));
    let keys: Vec<&String> = headers.keys().collect();
    assert_eq!(keys[0], "User-Agent");
    assert_eq!(
        headers.get("User-Agent").cloned().flatten().as_deref(),
        Some("kiana")
    );
}

#[test]
fn only_official_go_endpoint_receives_its_own_session_header() {
    let go = ClientIdentityTarget::new("opencode-go", "https://opencode.ai/inference/go/openai/v1");
    for id in ["pm-home-1", "worker-2"] {
        let headers = get_open_code_session_headers(&go, Some(id)).unwrap();
        assert_eq!(headers["x-opencode-session"].as_deref(), Some(id));
    }
    for invalid in [None, Some(""), Some("x\r\nother: invalid")] {
        assert!(get_open_code_session_headers(&go, invalid).is_none());
    }
    for url in [
        "https://opencode.ai.example/inference/go/openai/v1",
        "https://opencode.ai:8443/inference/go/",
        "http://opencode.ai/inference/go/",
        "https://example.invalid/opencode.ai/",
        "https://opencode.ai/other/",
    ] {
        let target = ClientIdentityTarget::new("opencode-go", url);
        assert!(get_open_code_session_headers(&target, Some("private")).is_none());
    }
    let custom_go = ClientIdentityTarget::new("custom", &go.base_url);
    assert!(get_open_code_session_headers(&custom_go, Some("private")).is_none());
    let custom = ClientIdentityTarget::new("custom", "https://example.test/v1");
    assert!(get_open_code_session_headers(&custom, Some("session-1")).is_none());
    assert!(get_open_code_session_headers(&custom, None).is_none());
    let other = ClientIdentityTarget::new("other", "https://example.test");
    assert!(get_open_code_session_headers(&other, Some("s")).is_none());
}
