use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use super::super::{RemoteArch, progress::SshProgress};
use super::*;

#[tokio::test]
async fn both_transports_report_original_daemon_bytes_in_chunks() {
    let bytes: Vec<_> = (0..=u8::MAX)
        .cycle()
        .take(2 * UPLOAD_CHUNK_BYTES + 3)
        .collect();
    for (windows, chunk_size) in [(false, UPLOAD_CHUNK_BYTES), (true, WINDOWS_CHUNK_BYTES)] {
        let events = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&events);
        let control = SshOperationControl {
            on_progress: Some(Arc::new(move |event| observed.lock().unwrap().push(event))),
            ..SshOperationControl::default()
        };
        let mut wire = Vec::new();
        DaemonUpload {
            bytes: &bytes,
            windows,
        }
        .write(&mut wire, &control)
        .await
        .unwrap();
        if windows {
            let encoded = wire
                .strip_suffix(WINDOWS_UPLOAD_END)
                .expect("Windows upload terminator");
            let encoded = encoded
                .strip_suffix(b"\n")
                .expect("last base64 line ending");
            let lines: Vec<_> = encoded.split(|byte| *byte == b'\n').collect();
            let (last, full_lines) = lines.split_last().unwrap();
            assert!(
                full_lines
                    .iter()
                    .all(|line| line.len() == BASE64_LINE_LENGTH)
            );
            assert!((1..=BASE64_LINE_LENGTH).contains(&last.len()));
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(lines.concat())
                .unwrap();
            assert_eq!(decoded, bytes);
        } else {
            assert_eq!(wire, bytes);
        }
        let progress: Vec<_> = [chunk_size, 2 * chunk_size, bytes.len()]
            .into_iter()
            .map(|transferred| upload_progress(transferred, bytes.len()))
            .collect();
        assert_eq!(*events.lock().unwrap(), progress);
    }
}

#[tokio::test]
async fn cancelling_a_windows_upload_does_not_send_the_end_marker() {
    let cancellation = CancellationToken::new();
    let cancel = cancellation.clone();
    let control = SshOperationControl {
        cancellation: Some(cancellation),
        on_progress: Some(Arc::new(move |_| cancel.cancel())),
    };
    let mut wire = Vec::new();
    let result = DaemonUpload {
        bytes: b"daemon",
        windows: true,
    }
    .write(&mut wire, &control)
    .await;
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(wire, b"ZGFlbW9u\n");
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_after_first_progress_reaps_the_upload_process() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let directory = tempfile::tempdir().unwrap();
    let ssh = directory.path().join("ssh");
    let upload_pid = directory.path().join("upload-pid");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\nfor last do :; done\ncase \"$last\" in\n  *'cat >'*) printf '%s' \"$$\" > {}; head -c {UPLOAD_CHUNK_BYTES} > /dev/null; exec sleep 60 ;;\n  *) echo missing ;;\nesac\n",
            quote_posix(upload_pid.to_str().unwrap()),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).unwrap();
    let binary = directory.path().join("daemon");
    let size = 32 * UPLOAD_CHUNK_BYTES;
    std::fs::write(&binary, vec![0u8; size]).unwrap();
    let remote = test_remote();
    let mut target = test_target(directory.path());
    target.ssh = Some(ssh.to_str().unwrap().to_owned());

    let cancellation = CancellationToken::new();
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&events);
    let control = SshOperationControl {
        cancellation: Some(cancellation.clone()),
        on_progress: Some(Arc::new(move |event| {
            observed.lock().unwrap().push(event);
        })),
    };
    let (result, pid) = tokio::time::timeout(Duration::from_secs(5), async {
        let cancel = async {
            loop {
                if let Ok(record) = std::fs::read_to_string(&upload_pid)
                    && let Ok(pid) = record.parse::<libc::pid_t>()
                    && events.lock().unwrap().len() >= 3
                {
                    cancellation.cancel();
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::join!(
            deploy_daemon_with_control(&target, &remote, binary.to_str(), &control),
            cancel,
        )
    })
    .await
    .expect("upload is cancelled promptly");
    let error = result.expect_err("cancelled upload fails");
    assert!(matches!(error, SshFailure::Cancelled { .. }), "{error}");
    let events = events.lock().unwrap();
    assert_eq!(
        events[..3],
        [
            SshProgress {
                stage: SshProgressStage::CheckingDaemon,
                transferred_bytes: 0,
                total_bytes: None
            },
            upload_progress(0, size),
            upload_progress(UPLOAD_CHUNK_BYTES, size),
        ],
    );
    assert!(events.last().unwrap().transferred_bytes < size as u64);
    // SAFETY: Signal zero only checks whether a process exists.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "the SSH child was reaped"
    );
}

#[tokio::test]
async fn missing_daemon_diagnostic_explains_how_to_build_it_without_echoing_the_path() {
    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("private-daemon-path");
    let error = deploy_daemon(
        &test_target(directory.path()),
        &test_remote(),
        binary.to_str(),
    )
    .await
    .unwrap_err();
    let message = error.message();
    assert!(message.contains("could not be found"), "{message}");
    assert!(message.contains("fake-host"), "{message}");
    assert!(
        message.contains("cargo build --release -p kiana-env"),
        "{message}"
    );
    assert!(!message.contains("private-daemon-path"), "{message}");
}

fn upload_progress(bytes: usize, total: usize) -> SshProgress {
    SshProgress {
        stage: SshProgressStage::UploadingDaemon,
        transferred_bytes: bytes as u64,
        total_bytes: Some(total as u64),
    }
}

fn test_target(directory: &Path) -> SshTarget {
    SshTarget::new(
        "fake-host",
        directory.join("known-hosts").to_str().unwrap(),
        "kiana-fake",
    )
}

fn test_remote() -> RemotePlatform {
    RemotePlatform {
        platform: RemotePlatformName::Linux,
        arch: RemoteArch::X64,
        home: "/home/me".to_owned(),
        shell: None,
        warnings: Vec::new(),
    }
}
