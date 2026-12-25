use crate::ops_support;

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
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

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

    fn assets(dir: &Path) -> String {
        for name in ["manifest.json", "manifest.json.sig", "SHA256SUMS"] {
            fs::copy(fixture("dist").join(name), dir.join(name)).unwrap();
        }
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.join(platform_archive()))
                .status()
                .unwrap()
                .success()
        );
        dir.join("manifest.json").to_str().unwrap().to_owned()
    }

    async fn await_archive(dir: &Path) -> fs::File {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(dir.join(platform_archive()))
                {
                    Ok(writer) => return writer,
                    Err(e) if e.raw_os_error() == Some(libc::ENXIO) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(e) => panic!("open archive pipe: {e}"),
                }
            }
        })
        .await
        .expect("updater opened the archive")
    }

    #[tokio::test]
    async fn concurrent_updates_download_once() {
        let w = Workspace::new();
        let dist = tempfile::tempdir().unwrap();
        let manifest = assets(dist.path());
        let mut cmd = update_command(&w, w.root(), &manifest);
        cmd.env_remove("KIANA_OFFLINE").args(["--yes", "--json"]);
        let (first, stdout, stderr) = launch(&mut cmd);
        let mut writer = await_archive(dist.path()).await;
        let second = tokio::task::spawn_blocking(move || run(&mut cmd))
            .await
            .unwrap();
        code(&second, 0);
        assert_eq!(json_output(&second)["status"], "in_progress");
        writer
            .write_all(&fs::read(fixture("dist").join(platform_archive())).unwrap())
            .unwrap();
        drop(writer);
        let output = tokio::task::spawn_blocking(move || finish(first, stdout, stderr))
            .await
            .unwrap();
        code(&output, 0);
        assert_eq!(json_output(&output)["status"], "updated");
        assert_eq!(fs::read_dir(w.root().join("releases")).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn sigkill_releases_flock() {
        let w = Workspace::new();
        let dist = tempfile::tempdir().unwrap();
        let manifest = assets(dist.path());
        let mut cmd = update_command(&w, w.root(), &manifest);
        cmd.env_remove("KIANA_OFFLINE").args(["--yes", "--json"]);
        let (mut child, _, _) = launch(&mut cmd);
        let _writer = await_archive(dist.path()).await;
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
    }
}
