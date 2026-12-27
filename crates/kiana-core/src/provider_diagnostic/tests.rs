use super::*;
#[test]
fn no_numbers_from_bodies_or_ports() {
    assert!(hint("model-404 not found").is_none());
    assert!(hint(r#"400: {"code": 500}"#).is_none());
    assert!(hint("HTTP 429: quota").unwrap().contains("限流"));
    let text =
        hint("The network request timed out. Target endpoint http://localhost:500. Next.").unwrap();
    assert!(text.contains("localhost:500"));
    assert!(!text.contains("上游服务出错"));
    assert_eq!(
        retry("503: busy", 2, 1050),
        "上游服务出错，正在第 2 次重试，约 2 秒后再请求"
    );
}

#[test]
fn classified_reasons_follow_priority_and_keep_goldens() {
    for golden in [
        "provider failure",
        "custom fail",
        "Request error",
        "",
        "Request aborted",
        "assistantMsg.content is not iterable",
        "boom",
        "second failed",
    ] {
        assert_eq!(classified_request_failure(golden), None, "{golden}");
    }
    let auth =
        classified_request_failure("401 image model does not support image sk-LIVESECRET").unwrap();
    assert!(auth.contains("密钥") && !auth.contains("LIVESECRET"));
    assert!(
        classified_request_failure("HTTP 403 forbidden")
            .unwrap()
            .contains("密钥")
    );
    assert!(
        classified_request_failure("HTTP 429: quota")
            .unwrap()
            .contains("限流")
    );
    assert!(is_vision_capability_error(
        "missing manifest:vision, adapter:vision"
    ));
    assert!(
        classified_request_failure("missing manifest:vision")
            .unwrap()
            .contains("不支持图片")
    );
    assert!(
        classified_request_failure("401 audio not supported")
            .unwrap()
            .contains("密钥")
    );
    let audio = classified_request_failure("400 audio input not supported").unwrap();
    assert_eq!(
        audio,
        classified_request_failure("audio input not supported").unwrap()
    );
    assert!(audio.contains("附件类型"));
    assert!(
        classified_request_failure("400 image input rejected")
            .unwrap()
            .contains("拒绝了图片输入")
    );
    for raw in [
        "error sending request: connection refused http://127.0.0.1:54321",
        "request timed out",
    ] {
        let net = classified_request_failure(raw).unwrap();
        assert!(net.contains("网络连接失败或超时") && !net.contains("54321"));
    }
    for raw in [
        "Network error from a refused connection to the local service. Target endpoint http://127.0.0.1:41065. Start the local model service",
        "Network error from a refused connection. Target endpoint http://example.invalid:8080/v1. Check that the server is running",
        "Network error prevented the request from completing. Target endpoint http://example.invalid. Verify the endpoint",
        "The network request timed out. Target endpoint http://example.invalid. Check whether the server",
        "Network error from a connection reset before the request completed. Target endpoint http://example.invalid.",
    ] {
        let net = explain_request_failure(raw);
        assert!(net.contains("网络"), "{raw} -> {net}");
        assert!(!net.contains("Target endpoint"), "{raw} -> {net}");
    }
    assert!(classified_request_failure("Request aborted").is_none());
    const AUTH: &str = "密钥无效或没有权限；请重新填写 API 密钥后重试。";
    const RATE: &str = "模型请求被限流或额度不足；请稍后重试或检查套餐额度。";
    const IMG: &str = "当前模型或上游拒绝了图片输入；原图已保留，可换用支持图片的模型重试，或调整图片尺寸/格式后重试。";
    for (raw, expected) in [
        (
            r#"{"error":{"code":401,"message":"Invalid image input"}}"#,
            AUTH,
        ),
        (r#"{"error":{"code":429,"message":"quota"}}"#, RATE),
        ("AccessDeniedException: User not authorized", AUTH),
        ("UnrecognizedClientException: security token invalid", AUTH),
        ("Throttling error: Rate exceeded", RATE),
        ("400 Invalid image file format", IMG),
        ("400 Invalid image attachment", IMG),
        (
            "400 Unsupported image size: dimensions exceed maximum of 8192 pixels",
            IMG,
        ),
    ] {
        assert_eq!(explain_request_failure(raw), expected, "{raw}");
        assert_eq!(
            classified_request_failure(raw).as_deref(),
            Some(expected),
            "{raw}"
        );
    }
    assert!(!is_vision_capability_error(
        "400 Unsupported image size: dimensions exceed maximum of 8192 pixels"
    ));
    assert!(is_vision_capability_error(
        "manifest:vision unsupported image size"
    ));
    for secret_msg in [
        "Invalid api_key=sk-liveSecret123456",
        "weird 'sk-liveSecret123456' failed",
        "weird AIzaSyA1b2C3d4E5f6G7h8 failed",
        "weird ghp_16C7e42F292c6912E7710c838347 failed",
        "weird gho_A1b2C3d4E5f6G7h8 failed",
    ] {
        for out in [explain_request_failure(secret_msg), safe_detail(secret_msg)] {
            for secret in ["liveSecret123456", "AIzaSy", "16C7e42", "ghp_", "gho_"] {
                assert!(!out.contains(secret), "{secret_msg} -> {out}");
            }
        }
    }
}

#[test]
fn the_providers_own_reason_survives_without_credentials() {
    let raw = r#"403: {"error":{"message":"task-42: this model is not enabled for your project","key":"sk-LIVESECRET"}}"#;
    let detail = safe_detail(raw);
    assert!(
        detail.contains("task-42: this model is not enabled for your project"),
        "{detail}"
    );
    assert!(!detail.contains("LIVESECRET"), "{detail}");
    assert!(safe_detail(&"x".repeat(5_000)).chars().count() <= 601);
    assert!(explain_request_failure("404 model not found").contains("这个模型在上游不存在"));
}

#[test]
fn fallback_redacts_bearer_and_sk_tokens() {
    let raw = "weird failure Authorization: Bearer toksecret999 x sk-LIVESECRET {\"api_key\":\"toksecret999\"}\u{7}";
    let out = explain_request_failure(raw);
    assert!(out.contains("Bearer ***") && out.contains("sk-***"));
    for secret in ["LIVESECRET", "toksecret999", "api_key", "{"] {
        assert!(!out.contains(secret), "{out}");
    }
    assert!(out.chars().count() <= 200);
    assert!(explain_request_failure("\u{0}\n").contains("模型请求未完成"));
}
