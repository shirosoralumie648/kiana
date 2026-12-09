#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

use kiana_sandbox::{SandboxError, SandboxManager, SandboxPolicy, SandboxType, SpawnOptions};
use tokio::io::AsyncReadExt;

fn landlock_manager(policy: SandboxPolicy, cwd: &Path) -> Option<SandboxManager> {
    match SandboxManager::with_type(SandboxType::LinuxLandlock, policy, cwd) {
        Ok(manager) => Some(manager),
        Err(SandboxError::Unavailable { reason, .. }) if reason.contains("running kernel") => None,
        Err(error) => panic!("prepare Landlock: {error}"),
    }
}

async fn shell(manager: &SandboxManager, script: &str, options: &SpawnOptions) -> Output {
    manager
        .spawn("/bin/sh", &["-ec".into(), script.into()], options)
        .unwrap()
        .wait_with_output()
        .await
        .unwrap()
}

#[tokio::test]
async fn read_only_landlock_uses_private_scratch_in_direct_and_relayed_launches() {
    let fixture = tempfile::tempdir().unwrap();
    let Some(manager) = landlock_manager(SandboxPolicy::read_only(), fixture.path()) else {
        return;
    };
    let options = SpawnOptions {
        cwd: Some(fixture.path().into()),
        env: Some(vec![
            ("TMPDIR".into(), fixture.path().into()),
            ("TMP".into(), fixture.path().into()),
            ("TEMP".into(), fixture.path().into()),
        ]),
        ..Default::default()
    };
    let output = shell(
        &manager,
        r#"
            test "$TMPDIR" = "$TMP" && test "$TMPDIR" = "$TEMP"
            printf payload > "$TMPDIR/fixture"
            test "$(cat "$TMPDIR/fixture")" = payload
            ! (printf denied > outside-scratch) 2>/dev/null || exit 15
            printf '%s' "$TMPDIR"
        "#,
        &options,
    )
    .await;
    assert!(output.status.success(), "{:?}", output);
    let scratch = PathBuf::from(String::from_utf8(output.stdout).unwrap());
    assert_ne!(scratch, fixture.path());
    assert_eq!(
        fs::metadata(&scratch).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let other = landlock_manager(SandboxPolicy::read_only(), fixture.path()).unwrap();
    let other_options = SpawnOptions {
        env: Some(vec![(
            "OTHER_SCRATCH".into(),
            scratch.as_os_str().to_owned(),
        )]),
        ..options.clone()
    };
    let output = shell(
        &other,
        r#"test "$TMPDIR" != "$OTHER_SCRATCH"; ! cat "$OTHER_SCRATCH/fixture" 2>/dev/null"#,
        &other_options,
    )
    .await;
    assert!(output.status.success(), "{:?}", output);

    let mut relay = manager
        .spawn_relayed(
            "/bin/sh",
            &[
                "-ec".into(),
                r#"test "$(cat "$TMPDIR/fixture")" = payload; printf '%s' "$TMPDIR""#.into(),
            ],
            &options,
        )
        .unwrap();
    let mut output = String::new();
    relay
        .child_mut()
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .await
        .unwrap();
    assert!(relay.child_mut().wait().await.unwrap().success());
    assert_eq!(Path::new(&output), scratch);
    drop(manager);
    assert!(!scratch.exists());
}

#[tokio::test]
async fn landlock_allows_read_only_home_configuration_and_safe_proc_metadata() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let workspace = fixture.path().join("workspace");
    for path in [&home, &workspace] {
        fs::create_dir(path).unwrap();
    }
    fs::write(home.join(".gitconfig"), "[user]\nname = Fixture\n").unwrap();
    for directory in [".ssh", ".aws", ".gnupg", ".kube", ".config"] {
        fs::create_dir(home.join(directory)).unwrap();
        fs::write(home.join(directory).join("fixture.key"), "fixture").unwrap();
    }
    for name in [".env", "fixture.pem", "fixture.key"] {
        fs::write(workspace.join(name), "fixture").unwrap();
    }
    for directory in ["source", "destination"] {
        fs::create_dir(workspace.join(directory)).unwrap();
    }
    fs::write(workspace.join("source/build-output"), "artifact").unwrap();
    fs::write(workspace.join("public.txt"), "public").unwrap();
    let Some(manager) = landlock_manager(SandboxPolicy::workspace_write(&workspace), &workspace)
    else {
        return;
    };
    assert!(
        manager
            .policy()
            .unreadable_paths()
            .contains(&PathBuf::from("/var/run/docker.sock"))
    );
    let options = SpawnOptions {
        cwd: Some(workspace.clone()),
        env: Some(vec![("HOME".into(), home.as_os_str().to_owned())]),
        ..Default::default()
    };
    let output = shell(
        &manager,
        r#"
            grep -F Fixture "$HOME/.gitconfig"
            if command -v git >/dev/null; then
                test "$(git config --global --get user.name)" = Fixture
            fi
            cat /proc/cpuinfo /proc/meminfo /proc/stat /proc/version >/dev/null
            readlink /proc/self/exe >/dev/null
            ! ls /proc/self/fd >/dev/null 2>&1 || exit 22
            ! cat /proc/1/status >/dev/null 2>&1 || exit 23
            test "$(cat public.txt)" = public
            ls . >/dev/null
            printf permitted > output.txt
            ! (printf denied >> "$HOME/.gitconfig") 2>/dev/null || exit 24
            for path in "$HOME"/.ssh "$HOME"/.aws "$HOME"/.gnupg "$HOME"/.kube; do
                ! ls "$path" >/dev/null 2>&1 || exit 25
            done
            for path in .env fixture.pem fixture.key "$HOME"/.config/fixture.key; do
                ! cat "$path" >/dev/null 2>&1 || exit 26
            done
            mv source/build-output destination/result
            test "$(cat destination/result)" = artifact
            ! mv .env destination/fixture >/dev/null 2>&1 || exit 27
            test ! -e destination/fixture
        "#,
        &options,
    )
    .await;
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(
        fs::read_to_string(workspace.join("output.txt")).unwrap(),
        "permitted"
    );
    assert_eq!(
        fs::read_to_string(home.join(".gitconfig")).unwrap(),
        "[user]\nname = Fixture\n"
    );
}

#[tokio::test]
async fn landlock_supports_installed_development_tool_startup() {
    let workspace = tempfile::tempdir().unwrap();
    fs::write(workspace.path().join(".env"), "fixture").unwrap();
    let Some(manager) = landlock_manager(
        SandboxPolicy::workspace_write(workspace.path()),
        workspace.path(),
    ) else {
        return;
    };
    let options = SpawnOptions {
        cwd: Some(workspace.path().into()),
        ..Default::default()
    };
    let output = shell(
        &manager,
        r#"
            for tool in cargo npm git; do
                if command -v "$tool" >/dev/null; then
                    "$tool" --version
                fi
            done
            if command -v python3 >/dev/null; then
                python3 -c 'import os, tempfile; assert os.cpu_count(); f = tempfile.TemporaryFile(); f.write(b"ok"); f.seek(0); assert f.read() == b"ok"'
                printf "python3 tempfile ok\n"
            fi
        "#,
        &options,
    )
    .await;
    assert!(output.status.success(), "{:?}", output);
}
