use super::*;

#[test]
fn origin_precedence_never_falls_back_on_invalid_configuration() {
    let packaged = Some("https://packaged.invalid/");
    let legacy = Some("https://legacy.invalid");
    assert_eq!(resolve_origin(None, None, None), Ok(None));
    assert_eq!(
        resolve_origin(None, Some(""), legacy).unwrap().as_deref(),
        legacy
    );
    assert_eq!(
        resolve_origin(None, packaged, legacy).unwrap().as_deref(),
        Some("https://packaged.invalid")
    );
    let local = Some("http://127.0.0.1:8787");
    assert_eq!(
        resolve_origin(local, packaged, legacy).unwrap().as_deref(),
        local
    );
    for bad in [
        "http://remote.invalid",
        "https://user@wrong.invalid",
        "https://fake.invalid/evil",
        "https://wrong.invalid?token=bad",
    ] {
        assert!(resolve_origin(Some(bad), packaged, legacy).is_err());
        assert!(resolve_origin(None, Some(bad), legacy).is_err());
    }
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
    assert!(load_from(&link, 0).is_err());
    assert!(s.save_to(&link).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(load_from(&path, 0).is_err());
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
