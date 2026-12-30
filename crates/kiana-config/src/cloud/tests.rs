use super::*;

fn no_saved() -> Result<Option<String>, CloudError> {
    Ok(None)
}

fn saved(origin: &str) -> Result<Option<String>, CloudError> {
    Ok(Some(origin.to_owned()))
}

#[test]
fn origin_precedence_never_falls_back_on_invalid_configuration() {
    let packaged = Some("https://packaged.invalid/");
    let legacy = Some("https://legacy.invalid");
    assert!(
        resolve_origin(None, no_saved(), None, None)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        resolve_origin(None, no_saved(), Some(""), legacy)
            .unwrap()
            .as_deref(),
        legacy
    );
    assert_eq!(
        resolve_origin(None, no_saved(), packaged, legacy)
            .unwrap()
            .as_deref(),
        Some("https://packaged.invalid")
    );
    let local = Some("http://127.0.0.1:8787");
    assert_eq!(
        resolve_origin(local, no_saved(), packaged, legacy)
            .unwrap()
            .as_deref(),
        local
    );
    assert_eq!(
        resolve_origin(None, saved("https://stored.invalid"), packaged, legacy)
            .unwrap()
            .as_deref(),
        Some("https://stored.invalid")
    );
    assert_eq!(
        resolve_origin(local, saved("https://stored.invalid"), packaged, legacy)
            .unwrap()
            .as_deref(),
        local
    );
    for bad in [
        "http://remote.invalid",
        "https://user@wrong.invalid",
        "https://fake.invalid/evil",
        "https://wrong.invalid?token=bad",
    ] {
        assert!(resolve_origin(Some(bad), no_saved(), packaged, legacy).is_err());
        assert!(resolve_origin(None, no_saved(), Some(bad), legacy).is_err());
    }
    // 持久化文件里的地址非法时必须报错，不能回落到编译期地址。
    assert!(resolve_origin(None, saved("http://remote.invalid"), packaged, legacy).is_err());
    assert!(resolve_origin(None, Err(CloudError::InvalidOrigin), packaged, legacy).is_err());
}

#[cfg(unix)]
#[test]
fn save_origin_roundtrip_is_private_and_plain_text() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cloud-origin");
    assert_eq!(load_saved_origin_from(&path).unwrap(), None);
    save_origin_to(&path, "https://service.invalid/").unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "https://service.invalid\n"
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        load_saved_origin_from(&path).unwrap().as_deref(),
        Some("https://service.invalid")
    );
}

#[test]
fn saved_origin_rejects_invalid_content_without_falling_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cloud-origin");
    for content in [
        "http://remote.invalid\n",
        "https://service.invalid/path\n",
        "https://user@service.invalid\n",
        "https://service.invalid\nhttps://other.invalid\n",
        "\n",
    ] {
        fs::write(&path, content).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let error = load_saved_origin_from(&path).unwrap_err();
        assert!(
            error.to_string().contains("已保存的账号服务地址无效"),
            "{content:?}: {error}"
        );
    }
    fs::write(&path, [0xff, 0xfe]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(matches!(
        load_saved_origin_from(&path),
        Err(CloudError::InvalidSavedOrigin { reason: "encoding" })
    ));
}

#[cfg(unix)]
#[test]
fn saved_origin_rejects_broad_permissions_and_hard_links() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cloud-origin");
    save_origin_to(&path, "https://service.invalid/").unwrap();
    assert_eq!(
        load_saved_origin_from(&path).unwrap().as_deref(),
        Some("https://service.invalid")
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        load_saved_origin_from(&path),
        Err(CloudError::InvalidSavedOrigin {
            reason: "permissions"
        })
    ));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("cloud-origin-link");
    fs::hard_link(&path, &link).unwrap();
    assert!(matches!(
        load_saved_origin_from(&path),
        Err(CloudError::InvalidSavedOrigin {
            reason: "permissions"
        })
    ));
}

#[test]
fn save_origin_rejects_invalid_origins() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cloud-origin");
    for origin in [
        "http://remote.invalid",
        "https://user@service.invalid",
        "https://service.invalid/a",
        "https://service.invalid\nhttps://other.invalid",
    ] {
        let error = save_origin_to(&path, origin).unwrap_err();
        assert!(!error.to_string().contains("已保存"), "{origin}: {error}");
    }
    assert!(!path.exists());
}

fn session() -> DeviceSession {
    let id = uuid::Uuid::new_v4().to_string();
    DeviceSession::new(
        "https://service.invalid",
        uuid::Uuid::new_v4().to_string(),
        id.clone(),
        now_ms() + 120_000,
        format!("kds1.{id}.{}", "A".repeat(43)),
    )
    .unwrap()
}

#[test]
fn credential_roundtrip_binds_reply_to_origin_and_expires() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("device-session.json");
    let saved = session();
    assert!(load_from(&path, 0).unwrap().is_none());
    saved.save_to(&path).unwrap();
    let loaded = load_from(&path, 0).unwrap().unwrap();
    assert_eq!(loaded.device_id, saved.device_id);
    assert_eq!(loaded.relay_url(), "wss://service.invalid/api/mesh/relay");
    assert!(loaded.request(Method::GET, "//other.invalid/leak").is_err());
    assert!(loaded.request(Method::GET, "/\\other.invalid").is_err());
    assert!(load_from(&path, loaded.expires_at_ms).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn credential_file_is_private_and_symlinks_are_rejected() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("device-session.json");
    let link = dir.path().join("linked");
    let s = session();
    s.save_to(&path).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    symlink(&path, &link).unwrap();
    let error = load_from(&link, 0).err().unwrap();
    assert_eq!(error.kind(), "io");
    assert!(error.to_string().contains("无法读取设备凭据文件"));
    assert!(s.save_to(&link).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let error = load_from(&path, 0).err().unwrap();
    assert_eq!(error.kind(), "corrupt_credentials");
    assert!(error.to_string().contains("设备凭据文件已损坏"));
}

#[test]
fn remote_requires_https_and_identity_is_not_substitutable() {
    for origin in [
        "http://service.invalid",
        "http://localhost:8777",
        "https://u:p@example.com",
        "https://x/a",
        "https://x?token=1",
        "https://x#x",
        "file:///tmp",
    ] {
        assert!(validate_origin(origin).is_err(), "{origin}");
    }
    assert_eq!(
        validate_origin("http://127.0.0.1:8787/").unwrap(),
        "http://127.0.0.1:8787"
    );
    let mut s = session();
    s.device_id = uuid::Uuid::new_v4().to_string();
    assert!(s.validate().is_err());
}

async fn mock_session(server: &wiremock::MockServer) -> DeviceSession {
    let id = uuid::Uuid::new_v4().to_string();
    DeviceSession::new(
        &server.uri(),
        uuid::Uuid::new_v4().to_string(),
        id.clone(),
        now_ms() + 120_000,
        format!("kds1.{id}.{}", "A".repeat(43)),
    )
    .unwrap()
}

#[tokio::test]
async fn account_request_keeps_http_failure_classes_apart() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    for (status, kind) in [
        (401u16, "session_expired"),
        (403, "forbidden"),
        (429, "rate_limited"),
        (500, "server"),
        (404, "http_status"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let session = mock_session(&server).await;
        let error = session.devices().await.unwrap_err();
        assert_eq!(error.kind(), kind, "status {status}");
    }
}

#[tokio::test]
async fn account_request_204_is_empty_and_bad_json_is_invalid_response() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    assert!(
        mock_session(&server)
            .await
            .devices()
            .await
            .unwrap()
            .is_null()
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;
    let error = mock_session(&server).await.devices().await.unwrap_err();
    assert_eq!(error.kind(), "invalid_response");
}

#[tokio::test]
async fn a_slow_response_is_a_timeout() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
        .mount(&server)
        .await;
    let request = mock_session(&server)
        .await
        .request(Method::GET, "/api/devices")
        .unwrap()
        .timeout(Duration::from_millis(50));
    let error = account_request(request).await.unwrap_err();
    assert!(matches!(error, CloudError::Timeout(_)));
    assert_eq!(error.kind(), "timeout");
}

#[tokio::test]
async fn a_body_over_the_limit_is_response_too_large() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("x".repeat(2 * 1024 * 1024 + 1)))
        .mount(&server)
        .await;
    let error = mock_session(&server).await.devices().await.unwrap_err();
    assert!(matches!(
        error,
        CloudError::ResponseTooLarge { limit } if limit == 2 * 1024 * 1024
    ));
}

#[tokio::test]
async fn a_cut_off_body_is_response_interrupted() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).await.unwrap();
            assert!(
                read > 0,
                "client closed before completing the request headers"
            );
            request.extend_from_slice(&buffer[..read]);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nshort")
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
    });
    let id = uuid::Uuid::new_v4().to_string();
    let session = DeviceSession::new(
        &origin,
        uuid::Uuid::new_v4().to_string(),
        id.clone(),
        now_ms() + 120_000,
        format!("kds1.{id}.{}", "A".repeat(43)),
    )
    .unwrap();
    assert!(matches!(
        session.devices().await.unwrap_err(),
        CloudError::ResponseInterrupted(_)
    ));
    server.await.unwrap();
}

#[tokio::test]
async fn connection_failure_is_a_network_error_not_a_status() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        drop(stream);
    });
    let id = uuid::Uuid::new_v4().to_string();
    let session = DeviceSession::new(
        &origin,
        uuid::Uuid::new_v4().to_string(),
        id.clone(),
        now_ms() + 120_000,
        format!("kds1.{id}.{}", "A".repeat(43)),
    )
    .unwrap();
    assert_eq!(session.devices().await.unwrap_err().kind(), "network");
    server.await.unwrap();
}

#[test]
fn offline_mode_blocks_a_request_before_any_network() {
    let _offline = kiana_core::config::OfflineOverride::enable();
    assert!(matches!(
        session().request(Method::GET, "/api/devices"),
        Err(CloudError::Offline)
    ));
}

#[test]
fn io_display_is_chinese_and_keeps_the_path() {
    let error = CloudError::Io {
        context: "read",
        path: "/tmp/device-session.json".into(),
        source: std::io::Error::other("boom"),
    };
    assert_eq!(
        error.to_string(),
        "无法读取设备凭据文件：/tmp/device-session.json"
    );
}

#[test]
fn expired_session_is_rejected_before_any_request() {
    let id = uuid::Uuid::new_v4().to_string();
    let session = DeviceSession::new(
        "https://service.invalid",
        uuid::Uuid::new_v4().to_string(),
        id.clone(),
        0,
        format!("kds1.{id}.{}", "A".repeat(43)),
    )
    .unwrap();
    assert!(matches!(
        session.request(Method::GET, "/api/devices"),
        Err(CloudError::SessionExpired)
    ));
}

#[cfg(unix)]
#[test]
fn corrupt_credentials_are_a_typed_error() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("device-session.json");
    fs::write(&path, b"{not json").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let error = load_from(&path, 0).err().unwrap();
    assert_eq!(error.kind(), "corrupt_credentials");
    assert!(error.to_string().contains("设备凭据文件已损坏"));
    assert!(error.to_string().contains(&path.display().to_string()));
    assert!(std::error::Error::source(&error).is_some());
}
