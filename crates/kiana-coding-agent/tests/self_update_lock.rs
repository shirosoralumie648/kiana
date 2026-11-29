mod ops_support;

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use kiana_coding_agent::self_update::install::{clean_stale_exclusive, is_stale_exclusive};

#[test]
fn non_unix_stale_exclusive_cleaned() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("install.lock");
    let exclusive = lock.with_extension("exclusive");
    let now = SystemTime::now();
    let threshold = Duration::from_secs(600);
    let boundary = now - threshold;
    assert!(is_stale_exclusive(boundary, now, threshold));
    assert!(!is_stale_exclusive(
        boundary + Duration::from_secs(1),
        now,
        threshold
    ));
    assert!(!is_stale_exclusive(now + threshold, now, threshold));
    fs::write(&lock, b"lock").unwrap();
    fs::write(&exclusive, b"exclusive").unwrap();
    filetime::set_file_mtime(&exclusive, filetime::FileTime::from_system_time(boundary)).unwrap();
    assert!(clean_stale_exclusive(&lock, now + Duration::from_secs(1), threshold).unwrap());
    assert!(!exclusive.exists());
    assert_eq!(fs::read(lock).unwrap(), b"lock");
}

#[cfg(all(unix, any(target_arch = "x86_64", target_os = "macos")))]
mod processes {
    use super::*;
    use kiana_core::file_lock::FileLock;
    use ops_support::{
        Workspace, code, finish, fixture, install_old, json_output, launch, platform_archive, run,
        update_command,
    };
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn second_process_is_in_progress() {
        let w = Workspace::new();
        let _lock = FileLock::try_acquire_exclusive(w.root().join("install.lock"))
            .unwrap()
            .unwrap();
        let output =
            run(update_command(&w, w.root(), "/missing/manifest.json").args(["--yes", "--json"]));
        code(&output, 0);
        assert_eq!(json_output(&output)["status"], "in_progress");
        assert!(!w.root().join("releases").exists());
    }

    #[test]
    fn leftover_old_cleaned() {
        let w = Workspace::new();
        install_old(w.root(), "1.0.1");
        let old = w.root().join("current/bin/kiana.old");
        fs::write(&old, "obsolete").unwrap();
        let manifest = fixture("dist/manifest.json");
        let output =
            run(update_command(&w, w.root(), manifest.to_str().unwrap()).args(["--yes", "--json"]));
        code(&output, 0);
        assert!(!old.exists());
        assert_eq!(json_output(&output)["status"], "up_to_date");
    }

    async fn assets(delay: Duration) -> MockServer {
        let server = MockServer::start().await;
        for name in [
            "manifest.json".to_owned(),
            "SHA256SUMS".to_owned(),
            platform_archive(),
        ] {
            let response = ResponseTemplate::new(200)
                .set_body_bytes(fs::read(fixture("dist").join(&name)).unwrap());
            let response = if name == platform_archive() {
                response.set_delay(delay)
            } else {
                response
            };
            Mock::given(path(format!("/{name}")))
                .respond_with(response)
                .expect(1)
                .mount(&server)
                .await;
        }
        server
    }

    async fn await_archive(server: &MockServer) {
        let archive = format!("/{}", platform_archive());
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if server
                    .received_requests()
                    .await
                    .unwrap()
                    .iter()
                    .any(|request| request.url.path() == archive)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("updater requested the archive");
    }

    #[tokio::test]
    async fn concurrent_updates_download_once() {
        let w = Workspace::new();
        let server = assets(Duration::from_secs(2)).await;
        let manifest = format!("{}/manifest.json", server.uri());
        let mut cmd = update_command(&w, w.root(), &manifest);
        cmd.env_remove("KIANA_OFFLINE").args(["--yes", "--json"]);
        let (first, stdout, stderr) = launch(&mut cmd);
        await_archive(&server).await;
        let second = tokio::task::spawn_blocking(move || run(&mut cmd))
            .await
            .unwrap();
        code(&second, 0);
        assert_eq!(json_output(&second)["status"], "in_progress");
        let output = tokio::task::spawn_blocking(move || finish(first, stdout, stderr))
            .await
            .unwrap();
        code(&output, 0);
        assert_eq!(json_output(&output)["status"], "updated");
        assert_eq!(fs::read_dir(w.root().join("releases")).unwrap().count(), 1);
        server.verify().await;
    }

    #[tokio::test]
    async fn sigkill_releases_flock() {
        let w = Workspace::new();
        let server = assets(Duration::from_secs(60)).await;
        let manifest = format!("{}/manifest.json", server.uri());
        let mut cmd = update_command(&w, w.root(), &manifest);
        cmd.env_remove("KIANA_OFFLINE").args(["--yes", "--json"]);
        let (mut child, _, _) = launch(&mut cmd);
        await_archive(&server).await;
        assert!(
            FileLock::try_acquire_exclusive(w.root().join("install.lock"))
                .unwrap()
                .is_none()
        );
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(
            FileLock::try_acquire_exclusive(w.root().join("install.lock"))
                .unwrap()
                .is_some()
        );
        assert!(!Path::new(w.root()).join("install.exclusive").exists());
        server.verify().await;
    }
}
