#![cfg(unix)]

use crate::remote_common;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::{Arc, Mutex};

use kiana_tools::remote::deployment::{
    Deployment, DeploymentKind, DeploymentLifecycleEvent, DeploymentLifecycleHook, SshDeployment,
};
use kiana_tools::remote::{
    SshConnectOptions, SshProgress, SshProgressStage, SshTarget, connect_ssh, ssh_connection,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Lifecycle(Mutex<Vec<DeploymentLifecycleEvent>>);

impl DeploymentLifecycleHook for Lifecycle {
    fn on_event(&self, kind: DeploymentKind, event: DeploymentLifecycleEvent) {
        assert_eq!(kind, DeploymentKind::Ssh);
        self.0.lock().expect("hook events").push(event);
    }
}

#[tokio::test]
async fn eager_and_lazy_ssh_report_progress_through_the_daemon_handshake() {
    use SshProgressStage::{CheckingDaemon, ProbingPlatform, Ready, StartingDaemon};

    for eager in [true, false] {
        let directory = tempfile::tempdir().expect("temporary directory");
        let progress = Arc::new(Mutex::new(Vec::new()));
        let mut options = ssh_options(directory.path());
        options.control.on_progress = Some(Arc::new({
            let progress = progress.clone();
            move |event: SshProgress| progress.lock().expect("progress").push(event.stage)
        }));
        let connection = if eager {
            let connection = connect_ssh(options).await.expect("eager deployment");
            assert_eq!(*progress.lock().unwrap(), [ProbingPlatform, CheckingDaemon]);
            connection.connection
        } else {
            let connection = ssh_connection(options);
            assert!(progress.lock().unwrap().is_empty());
            connection.connection
        };
        connection.info().await.expect("SSH daemon handshake");
        assert_eq!(
            *progress.lock().unwrap(),
            [ProbingPlatform, CheckingDaemon, StartingDaemon, Ready]
        );
        connection.close();
    }
}

#[tokio::test]
async fn lazy_ssh_starts_no_daemon_when_cancelled_at_the_starting_stage() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let cancellation = CancellationToken::new();
    let mut options = ssh_options(directory.path());
    options.control.cancellation = Some(cancellation.clone());
    options.control.on_progress = Some(Arc::new(move |event| {
        if event.stage == SshProgressStage::StartingDaemon {
            cancellation.cancel();
        }
    }));

    let connection = ssh_connection(options).connection;
    let error = connection
        .info()
        .await
        .expect_err("daemon startup cancelled");
    assert_eq!(error.code, "aborted");
    assert!(error.message().contains("starting the kiana-env daemon"));
    assert!(!connection.is_alive());
}

fn ssh_options(directory: &std::path::Path) -> SshConnectOptions {
    let daemon = std::fs::canonicalize(remote_common::daemon_path()).expect("the daemon path");
    symlink(&daemon, directory.join("daemon")).expect("link the local daemon");
    let ssh = directory.join("ssh");
    std::fs::write(
        &ssh,
        r#"#!/bin/sh
for last do :; done
case "$last" in
  *uname*) printf '%s\n' 'KIANA-ENV-PROBE' 'Linux' 'x86_64' 'GNU/Linux' '/home/tester' '-' '-';;
  *sha256sum*) echo present;;
  *) exec "${0%/*}/daemon" serve --token "$last";;
esac
"#,
    )
    .expect("write the SSH stub");
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))
        .expect("make the SSH stub executable");
    let mut options = SshConnectOptions::new(SshTarget {
        host: "stub".to_owned(),
        user: None,
        port: None,
        identity_file: None,
        known_hosts_file: directory.join("known_hosts").to_string_lossy().into_owned(),
        host_key_alias: "stub".to_owned(),
        ssh: Some(ssh.to_string_lossy().into_owned()),
        config_file: None,
    });
    options.binary = Some(daemon.to_string_lossy().into_owned());
    options
}

#[tokio::test]
async fn ssh_deployment_starts_once_and_closes_connections_on_stop_and_drop() {
    use DeploymentLifecycleEvent::{Started, Starting, Stopped, Stopping};

    let directory = tempfile::tempdir().expect("temporary directory");
    let hook = Arc::new(Lifecycle::default());
    let deployment = SshDeployment::new(ssh_options(directory.path())).with_hook(hook.clone());
    let backend: &dyn Deployment = &deployment;
    assert_eq!(backend.kind(), DeploymentKind::Ssh);
    assert!(!backend.is_alive().await);
    backend.stop().await.expect("no-op stop");

    let (first_start, second_start) = tokio::join!(backend.start(), backend.start());
    first_start.expect("start");
    second_start.expect("coalesced start");
    assert!(backend.is_alive().await);
    let first = deployment.connection().await.expect("active connection");
    assert!(first.is_alive());
    backend.stop().await.expect("stop");
    assert!(!backend.is_alive().await);
    assert!(first.info().await.is_err(), "stop revokes cloned handles");

    backend.start().await.expect("restart");
    let second = deployment
        .connection()
        .await
        .expect("new active connection");
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(
        *hook.0.lock().expect("hook events"),
        [Starting, Started, Stopping, Stopped, Starting, Started]
    );
    drop(deployment);
    assert!(second.info().await.is_err(), "drop revokes cloned handles");
}
