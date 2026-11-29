use std::cell::Cell;
use std::fs;
use std::net::TcpListener;

use kiana_core::changelog::LatestKianaRelease;
use kiana_core::updates::{VERSION_CACHE_TTL_MS, VersionCache, VersionCheckPolicy, check_version};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const NOW: u64 = 1_700_000_000_000;

const POLICY: VersionCheckPolicy<'static> = VersionCheckPolicy {
    api_base_url: Some("https://example.invalid"),
    offline: false,
    offline_env: None,
    skip_env: None,
    is_source_build: false,
    check_enabled: true,
};

fn release(version: &str) -> LatestKianaRelease {
    LatestKianaRelease {
        version: version.to_owned(),
        package_name: Some("kiana".to_owned()),
        note: Some("Release note".to_owned()),
    }
}

#[tokio::test]
async fn cached_within_ttl() {
    let dir = tempfile::tempdir().unwrap();
    let requests = Cell::new(0);
    let fetch = || async {
        requests.set(requests.get() + 1);
        Ok(Some(release("1.2.3")))
    };

    for now in [NOW, NOW + VERSION_CACHE_TTL_MS - 1] {
        assert_eq!(
            check_version(dir.path(), now, &POLICY, fetch)
                .await
                .unwrap(),
            Some(release("1.2.3"))
        );
    }
    assert_eq!(requests.get(), 1);
    assert_eq!(
        fs::read_to_string(dir.path().join("version.json")).unwrap(),
        r#"{"schemaVersion":1,"latestVersion":"1.2.3","checkedAtMs":1700000000000,"dismissedVersion":null}"#
    );
}

#[tokio::test]
async fn stale_refreshes() {
    let dir = tempfile::tempdir().unwrap();
    let requests = Cell::new(0);
    let fetch = || async {
        requests.set(requests.get() + 1);
        Ok(Some(release(&format!("1.2.{}", requests.get()))))
    };

    for (now, version) in [(NOW, "1.2.1"), (NOW + 21 * 3_600_000, "1.2.2")] {
        assert_eq!(
            check_version(dir.path(), now, &POLICY, fetch)
                .await
                .unwrap(),
            Some(release(version))
        );
    }
    assert_eq!(requests.get(), 2);
    let cache = VersionCache::load(dir.path()).unwrap().unwrap();
    assert_eq!(cache.latest_version, "1.2.2");
    assert_eq!(cache.checked_at_ms, NOW + 21 * 3_600_000);
}

#[tokio::test]
async fn expiry_preserves_dismissed_version() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("version.json"),
        r#"{"schemaVersion":1,"latestVersion":"1.2.0","checkedAtMs":0,"dismissedVersion":"1.2.0"}"#,
    )
    .unwrap();
    let cache = VersionCache::load(dir.path()).unwrap().unwrap();
    assert!(cache.is_fresh(VERSION_CACHE_TTL_MS - 1));
    assert!(!cache.is_fresh(VERSION_CACHE_TTL_MS));
    check_version(dir.path(), VERSION_CACHE_TTL_MS, &POLICY, || async {
        Ok(Some(release("1.2.1")))
    })
    .await
    .unwrap();
    let cache = VersionCache::load(dir.path()).unwrap().unwrap();
    assert_eq!(cache.dismissed_version.as_deref(), Some("1.2.0"));
}

#[tokio::test]
async fn corrupt_file_rebuilt() {
    for corrupt in [
        &b"{\"schema"[..],
        b"{\"latestVersion\":\"1.0.0\",\"checkedAtMs\":0}",
        b"{\"schemaVersion\":1,\"latestVersion\":\"1.0.0\",\"checkedAtMs\":\"yesterday\"}",
        b"{\"schemaVersion\":2,\"latestVersion\":\"1.0.0\",\"checkedAtMs\":0}",
        b"[1,\"1.2.3\",0,null]",
        b"\xff",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("version.json");
        fs::write(&file, corrupt).unwrap();
        let requests = Cell::new(0);
        assert_eq!(
            check_version(dir.path(), NOW, &POLICY, || async {
                requests.set(requests.get() + 1);
                Ok(Some(release("1.2.3")))
            })
            .await
            .unwrap(),
            Some(release("1.2.3"))
        );
        assert_eq!(requests.get(), 1);
        assert_eq!(fs::read(file.with_extension("json.bak")).unwrap(), corrupt);
        let cache = VersionCache::load(dir.path()).unwrap().unwrap();
        assert_eq!(cache.latest_version, "1.2.3");
        assert_eq!(cache.checked_at_ms, NOW);
    }
}

#[tokio::test]
async fn skips_a_second_request_while_refreshing() {
    let dir = tempfile::tempdir().unwrap();
    check_version(dir.path(), NOW, &POLICY, || async {
        assert_eq!(
            check_version(dir.path(), NOW, &POLICY, || async {
                panic!("the refresh lock already has an owner");
            })
            .await
            .unwrap(),
            None
        );
        Ok(Some(release("1.2.3")))
    })
    .await
    .unwrap();

    assert_eq!(
        check_version(dir.path(), NOW, &POLICY, || async {
            panic!("the refresh published a fresh cache");
        })
        .await
        .unwrap(),
        Some(release("1.2.3"))
    );
}

#[tokio::test]
async fn wiremock_cache_request_counts() {
    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("wiremock needs a loopback socket: {error}");
            return;
        }
        Err(error) => panic!("cannot bind loopback: {error}"),
    };
    let server = MockServer::builder().listener(listener).start().await;
    Mock::given(method("GET"))
        .and(path("/api/latest-version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"version": "1.2.3"})))
        .mount(&server)
        .await;
    let base = server.uri();
    let policy = VersionCheckPolicy {
        api_base_url: Some(&base),
        ..POLICY
    };
    let dir = tempfile::tempdir().unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let fetch = || async {
        let response = client
            .get(format!("{base}/api/latest-version"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let text = response.text().await.unwrap();
        Ok(Some(serde_json::from_str(&text).unwrap()))
    };
    for (now, requests) in [
        (NOW, 1),
        (NOW + VERSION_CACHE_TTL_MS - 1, 1),
        (NOW + 21 * 3_600_000, 2),
    ] {
        let release = check_version(dir.path(), now, &policy, fetch)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(release.version, "1.2.3");
        assert_eq!(server.received_requests().await.unwrap().len(), requests);
    }
}
