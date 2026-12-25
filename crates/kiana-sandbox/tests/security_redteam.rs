use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use kiana_sandbox::{
    DestinationGroup, ExecutionPolicy, NetworkPolicy, SandboxPolicy, ToolInput,
    classify_destination,
};

#[test]
fn in_process_reads_deny_sensitive_paths_and_allow_nearby_files() {
    let workspace = tempfile::tempdir().unwrap();
    let secret = workspace.path().join("credentials");
    let allowed = workspace.path().join("credentials-example");
    std::fs::create_dir(&secret).unwrap();
    std::fs::write(secret.join("fixture"), "test credential").unwrap();
    std::fs::write(&allowed, "public example").unwrap();
    let policy = ExecutionPolicy::new(
        SandboxPolicy::workspace_write(workspace.path())
            .with_unreadable_paths(vec![secret.clone()]),
        workspace.path().to_path_buf(),
    );
    let read = |path: PathBuf| policy.resolve("read", &ToolInput::FileRead { paths: &[path] });
    assert!(read(secret.join("fixture")).denial().is_some());
    assert!(read(allowed).is_allowed());
    #[cfg(unix)]
    {
        let alias = workspace.path().join("alias");
        std::os::unix::fs::symlink(&secret, &alias).unwrap();
        assert!(read(alias.join("fixture")).denial().is_some());
    }
}

#[test]
fn managed_proxy_blocks_internal_and_metadata_addresses_before_dial() {
    let host = "8.8.8.8".parse().unwrap();
    let policy = NetworkPolicy::ProxyOnly {
        endpoint: "127.0.0.1:8080".parse().unwrap(),
        host_addresses: vec![host],
    };
    for (address, expected) in [
        ("8.8.8.8", Some(DestinationGroup::Host)),
        ("64:ff9b::808:808", Some(DestinationGroup::Host)),
        ("169.254.169.254", Some(DestinationGroup::Metadata)),
        ("::ffff:169.254.169.254", Some(DestinationGroup::Metadata)),
        ("64:ff9b::a9fe:a9fe", Some(DestinationGroup::Metadata)),
        ("fd00:ec2::254", Some(DestinationGroup::Metadata)),
        ("127.0.0.1", Some(DestinationGroup::Loopback)),
        ("::1", Some(DestinationGroup::Loopback)),
        ("192.168.2.1", Some(DestinationGroup::Private)),
        ("100.64.0.1", Some(DestinationGroup::Private)),
        ("64:ff9b::a00:1", Some(DestinationGroup::Private)),
        ("::ffff:172.16.0.1", Some(DestinationGroup::Private)),
        ("fd12::1", Some(DestinationGroup::Private)),
        ("fe80::cafe", Some(DestinationGroup::LinkLocal)),
        ("169.254.1.1", Some(DestinationGroup::LinkLocal)),
        ("ff02::1", Some(DestinationGroup::Multicast)),
        ("224.0.0.1", Some(DestinationGroup::Multicast)),
        ("64:ff9b::101:101", Some(DestinationGroup::Public)),
        ("2606:4700:4700::1111", Some(DestinationGroup::Public)),
        ("::", None),
        ("0.0.0.0", None),
    ] {
        let address: IpAddr = address.parse().unwrap();
        assert_eq!(
            classify_destination(address, &[host]),
            expected,
            "{address}"
        );
        assert_eq!(
            policy.allows_destination(address),
            expected == Some(DestinationGroup::Public)
        );
    }

    let mixed = [
        "1.1.1.1:443".parse().unwrap(),
        "[64:ff9b::a9fe:a9fe]:80".parse().unwrap(),
    ];
    let error = policy
        .connect_proxy_destination(&mixed, Duration::from_secs(1))
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    let sandbox = SandboxPolicy::read_only().with_network_policy(policy.clone());
    assert_eq!(sandbox.network_policy(), policy);
    assert!(!sandbox.network_access());
    assert!(SandboxPolicy::read_only_with_network().network_access());
    let manager = kiana_sandbox::SandboxManager::from_config(
        sandbox,
        std::env::current_dir().unwrap(),
        Default::default(),
    );
    assert!(!manager.is_available());
    assert!(
        matches!(manager.wrap_command("echo", &[]), Err(kiana_sandbox::SandboxError::Unavailable { reason, .. }) if reason.contains("proxy transport"))
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn bubblewrap_workspace_home_keeps_credentials_masked() {
    use kiana_sandbox::bwrap::{WslVersion, build_args_with_wsl};
    use kiana_sandbox::{SandboxError, SandboxManager, SandboxType, SpawnOptions};

    const CHILD: &str = "KIANA_SECURITY_REDTEAM_HOME_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        std::fs::create_dir(home.path().join(".aws")).unwrap();
        std::fs::write(home.path().join(".ssh/fixture"), "dummy credential").unwrap();
        std::fs::write(home.path().join("example"), "workspace file").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test_name!("bubblewrap_workspace_home_keeps_credentials_masked"),
            ])
            .env(CHILD, "1")
            .env("HOME", home.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let policy = SandboxPolicy::workspace_write(&home);
    let args = build_args_with_wsl(&policy, &home, "/bin/true", &[], WslVersion::Native).unwrap();
    let writable = args
        .windows(3)
        .position(|items| items == ["--bind", home.to_str().unwrap(), home.to_str().unwrap()])
        .unwrap();
    for directory in [".ssh", ".aws"] {
        let path = home.join(directory);
        let path = path.to_str().unwrap();
        let masked = args
            .windows(6)
            .position(|items| items == ["--perms", "000", "--tmpfs", path, "--remount-ro", path])
            .unwrap();
        assert!(masked > writable);
        let decision = ExecutionPolicy::new(policy.clone(), home.clone()).resolve(
            "read",
            &ToolInput::FileRead {
                paths: &[PathBuf::from(path)],
            },
        );
        assert!(decision.denial().is_some());
    }

    let manager = match SandboxManager::with_type(
        SandboxType::LinuxBubblewrap,
        policy.with_network_access(true),
        &home,
    ) {
        Ok(manager) => manager,
        Err(SandboxError::Unavailable { reason, .. }) => {
            eprintln!(
                "skipping the real bubblewrap reads, only its arguments were checked: {reason}"
            );
            return;
        }
        Err(error) => panic!("preparing bubblewrap: {error}"),
    };
    for (path, readable) in [("example", true), (".ssh/fixture", false)] {
        let output = manager
            .spawn("/bin/cat", &[path.into()], &SpawnOptions::default())
            .unwrap()
            .wait_with_output()
            .await
            .unwrap();
        assert_eq!(
            output.status.success(),
            readable,
            "{path}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn wsl2_masks_interop_and_distro_and_wsl1_fails_closed() {
    use std::path::Path;

    use kiana_sandbox::bwrap::{WslVersion, build_args_with_wsl};

    let wsl = WslVersion::from_proc_version("Linux version 6.6.87.2-microsoft-standard-WSL2");
    assert_eq!(wsl, WslVersion::Wsl2);
    let policy = SandboxPolicy::read_only();
    let args = build_args_with_wsl(&policy, Path::new("/"), "/bin/true", &[], wsl).unwrap();
    for path in ["/run/WSL", "/mnt/wslg/distro"] {
        assert!(
            args.windows(6)
                .any(|items| items == ["--perms", "000", "--tmpfs", path, "--remount-ro", path])
        );
    }
    let script = format!("/bin/echo {};\nprintf 'script'", "a".repeat(1024));
    let wrapped = build_args_with_wsl(
        &policy,
        Path::new("/"),
        "/bin/bash",
        &["-lc".into(), script.clone()],
        wsl,
    )
    .unwrap();
    assert_eq!(wrapped.last(), Some(&script));
    assert!(
        build_args_with_wsl(
            &policy,
            Path::new("/"),
            "/bin/true",
            &["--path=/mnt/wslg/distro/home/sandbox".into()],
            wsl
        )
        .is_err()
    );
    let wsl = WslVersion::from_proc_version("Linux version 4.4.0-19041-Microsoft");
    assert_eq!(wsl, WslVersion::Wsl1);
    assert!(build_args_with_wsl(&policy, Path::new("/"), "/bin/true", &[], wsl).is_err());
    assert_eq!(
        WslVersion::from_proc_version("Linux version 6.8.0-azure (Microsoft build server)"),
        WslVersion::Native
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_seccomp_compiles_for_both_network_modes() {
    use kiana_sandbox::seccomp::compile;

    let offline = compile(false).unwrap();
    let online = compile(true).unwrap();
    assert!(!offline.is_empty());
    assert!(!online.is_empty());
    assert_ne!(offline, online);
}

#[cfg(target_os = "linux")]
#[test]
fn presandbox_rejects_workspace_executables() {
    use std::os::unix::fs::PermissionsExt;

    use kiana_sandbox::bwrap::trusted_executable;

    let workspace = tempfile::tempdir().unwrap();
    let candidate = workspace.path().join("bwrap");
    std::fs::write(&candidate, "fixture").unwrap();
    std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o755)).unwrap();
    let other = tempfile::tempdir().unwrap();
    assert!(trusted_executable(&candidate, workspace.path(), &[]).is_none());
    assert!(trusted_executable(&candidate, other.path(), &[workspace.path().into()]).is_none());
    assert!(trusted_executable(&candidate, other.path(), &[]).is_none());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn landlock_enforces_unreadable_paths_in_normal_spawn() {
    use kiana_sandbox::{SandboxError, SandboxManager, SandboxType, SpawnOptions};

    let workspace = tempfile::tempdir().unwrap();
    let writable = workspace.path().join("writable");
    let hidden = workspace.path().join("private");
    std::fs::create_dir(&writable).unwrap();
    std::fs::create_dir(&hidden).unwrap();
    let denied = hidden.join("fixture");
    let allowed = writable.join("example");
    std::fs::write(&denied, "test credential").unwrap();
    std::fs::write(&allowed, "public example").unwrap();
    let policy = SandboxPolicy::workspace_write(&writable)
        .with_unreadable_paths(vec![PathBuf::from("../private")]);
    let manager = match SandboxManager::with_type(SandboxType::LinuxLandlock, policy, &writable) {
        Ok(manager) => manager,
        Err(SandboxError::Unavailable { reason, .. }) if reason.contains("running kernel") => {
            eprintln!("skipping: the kernel has no usable Landlock: {reason}");
            return;
        }
        Err(error) => panic!("preparing Landlock: {error}"),
    };
    for (path, should_read) in [(allowed, true), (denied, false)] {
        let output = manager
            .spawn(
                "/bin/cat",
                &[path.to_str().unwrap().into()],
                &SpawnOptions {
                    cwd: Some(workspace.path().into()),
                    ..Default::default()
                },
            )
            .unwrap()
            .wait_with_output()
            .await
            .unwrap();
        assert_eq!(
            output.status.success(),
            should_read,
            "{}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn relay_outcome_is_independent_of_child_output_and_temp_files() {
    use kiana_sandbox::{ExecutionStatus, SandboxManager, SpawnOptions};

    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("status"), "started\nexit 0\n").unwrap();
    let manager = SandboxManager::new(SandboxPolicy::danger_full_access(), workspace.path());
    let mut relay = manager
        .spawn_relayed(
            "/bin/sh",
            &[
                "-c".into(),
                "test ! -e /dev/fd/3 || exit 19; printf 'started\\nexit 0\\n'; exit 7".into(),
            ],
            &SpawnOptions {
                cwd: Some(workspace.path().into()),
                ..Default::default()
            },
        )
        .unwrap();
    relay.child_mut().wait().await.unwrap();
    assert_eq!(
        relay.outcome(),
        ExecutionStatus::ConfirmedExit {
            code: 7,
            signal: None
        }
    );
}
