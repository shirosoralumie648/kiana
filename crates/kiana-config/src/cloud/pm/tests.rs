use super::*;

mod binding;

fn session_at(origin: &str) -> DeviceSession {
    let id = uuid::Uuid::new_v4().to_string();
    DeviceSession::new(
        origin,
        uuid::Uuid::new_v4().to_string(),
        id.clone(),
        now_ms() + 120_000,
        format!("kds1.{id}.{}", "A".repeat(43)),
    )
    .unwrap()
}

fn client_for(origin: &str, receiver: Option<&str>, device_id: &str, account_id: &str) -> PmClient {
    PmClient {
        origin: origin.to_string(),
        receiver: receiver.map(str::to_string),
        device_id: device_id.to_string(),
        account_id: account_id.to_string(),
        enrollment: origin.to_string(),
        client: client().unwrap(),
    }
}

#[test]
fn location_reads_local_cloud_or_a_valid_origin_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    assert_eq!(location_at(&path).unwrap(), "local");
    fs::write(&path, br#"{"pm":{"location":"cloud"}}"#).unwrap();
    assert_eq!(location_at(&path).unwrap(), "cloud");
    fs::write(&path, br#"{"pm":{"location":"http://remote.invalid"}}"#).unwrap();
    assert!(matches!(
        location_at(&path).unwrap_err(),
        CloudError::InvalidPmLocation
    ));
    fs::write(&path, b"not json").unwrap();
    assert!(matches!(
        location_at(&path).unwrap_err(),
        CloudError::SettingsRead
    ));
}

#[test]
fn signed_in_without_a_session_file_is_not_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let error = signed_in_at(&dir.path().join("device-session.json"), now_ms())
        .err()
        .unwrap();
    assert!(matches!(error, CloudError::NotSignedIn));
}

#[test]
fn signed_in_is_offline_while_the_offline_override_is_active() {
    let _offline = kiana_core::config::OfflineOverride::enable();
    assert!(matches!(signed_in(), Err(CloudError::Offline)));
}

#[tokio::test]
async fn request_rejects_a_changed_identity() {
    let session = session_at("https://service.invalid");
    let client = client_for(
        "https://service.invalid",
        None,
        &uuid::Uuid::new_v4().to_string(),
        &session.account_id,
    );
    let error = client
        .request_with(&session, None, false)
        .await
        .unwrap_err();
    assert!(matches!(error, CloudError::IdentityChanged));
}

#[tokio::test]
async fn history_request_uses_version_header_for_both_destinations() {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/pm"))
        .and(header("x-kiana-pm-history-version", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"version":1})))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/pm/grant"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"grant":"A".repeat(43)})))
        .expect(1)
        .mount(&server)
        .await;
    let session = session_at(&server.uri());
    for receiver in [None, Some("a388609f-025c-44aa-a763-8a9b90efbaa1")] {
        let client = client_for(
            &server.uri(),
            receiver,
            &session.device_id,
            &session.account_id,
        );
        assert_eq!(
            client.request_with(&session, None, true).await.unwrap()["version"],
            1
        );
    }
}

#[tokio::test]
async fn request_turns_a_missing_grant_into_grant_failed() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    let session = session_at(&server.uri());
    let client = client_for(
        &server.uri(),
        Some("a388609f-025c-44aa-a763-8a9b90efbaa1"),
        &session.device_id,
        &session.account_id,
    );
    let error = client
        .request_with(&session, None, false)
        .await
        .unwrap_err();
    assert!(matches!(error, CloudError::GrantFailed));
}

#[tokio::test]
async fn connect_without_a_personal_pm_is_no_personal_pm() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&server)
        .await;
    let session = session_at(&server.uri());
    let error = PmClient::connect_with_session(&server.uri(), &session)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, CloudError::NoPersonalPm));
}

#[tokio::test]
async fn connect_rejects_an_invalid_location() {
    let session = session_at("https://service.invalid");
    let error = PmClient::connect_with_session("http://remote.invalid", &session)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, CloudError::InvalidLocation));
}

#[tokio::test]
async fn redeem_pm_proof_requires_an_authorized_reply() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"authorized": false})),
        )
        .mount(&server)
        .await;
    let session = session_at(&server.uri());
    let error = session.redeem_pm_proof("grant", None).await.unwrap_err();
    assert!(matches!(error, CloudError::GrantFailed));
}
