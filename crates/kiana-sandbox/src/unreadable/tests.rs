use std::fs::{self, Permissions};
use std::io::ErrorKind;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use crate::{ExecutionPolicy, SandboxPolicy, SandboxToml, ToolInput};

struct LockedDirectory(PathBuf);

#[test]
fn native_codemode_cache_and_keys_are_unreadable_by_default() {
    let home = std::env::home_dir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let policy = ExecutionPolicy::new(SandboxPolicy::read_only(), workspace.path());
    for path in [
        home.join(".cache/kiana/codemode/v1/fixture.cwasm"),
        home.join(".kiana/keys/codemode-cache.key"),
    ] {
        assert_eq!(
            policy.resolve("read", &read(&path)).denial().unwrap().code,
            "UNREADABLE_PATH"
        );
    }
}

impl Drop for LockedDirectory {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, Permissions::from_mode(0o700));
    }
}

fn with_locked_directory(test: impl FnOnce(&Path, &Path, &Path)) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let physical = root.join("physical");
    let locked = physical.join("locked");
    let target = locked.join("socket");
    fs::create_dir_all(&locked).unwrap();
    fs::write(&target, "protected").unwrap();
    symlink("physical", root.join("alias")).unwrap();
    fs::set_permissions(&locked, Permissions::from_mode(0o000)).unwrap();
    let _restore = LockedDirectory(locked.clone());

    // Privileged accounts can traverse mode-000 directories.
    if let Err(error) = target.canonicalize() {
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        test(&root, &locked, &target);
    }
}

fn workspace_with_ambient_path(root: &Path, ambient_path: &Path) -> SandboxPolicy {
    SandboxPolicy::workspace_write(root).with_inherited_unreadable_paths(
        &SandboxPolicy::read_only(),
        |path| {
            (path == Path::new("/run/podman/podman.sock"))
                .then(|| ambient_path.to_path_buf())
                .into_iter()
                .collect()
        },
    )
}

#[test]
fn inaccessible_ambient_path_preserves_lexical_and_resolved_denies() {
    with_locked_directory(|root, locked, target| {
        let alias = root.join("alias/./locked/socket");
        let sandbox = workspace_with_ambient_path(root, &alias);
        let protected = sandbox.unreadable_path_variants(root).unwrap();
        assert!(protected.contains(&root.join("alias/locked/socket")));
        assert!(protected.contains(&target.to_path_buf()));

        let policy = ExecutionPolicy::new(sandbox.clone(), root);
        let unrelated = root.join("notes.txt");
        assert!(policy.resolve("read", &read(&unrelated)).is_allowed());
        assert_eq!(policy.check_write_path(&unrelated).unwrap(), unrelated);

        #[cfg(target_os = "linux")]
        {
            let args = crate::bwrap::build_args_with_wsl(
                &sandbox,
                root,
                "/bin/sh",
                &[],
                crate::bwrap::WslVersion::Native,
            )
            .unwrap();
            let locked = locked.to_str().unwrap();
            assert!(args.windows(6).any(|window| {
                window == ["--perms", "000", "--tmpfs", locked, "--remount-ro", locked]
            }));
        }

        fs::set_permissions(locked, Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            policy
                .resolve("read", &read(&target.to_path_buf()))
                .denial()
                .unwrap()
                .code,
            "UNREADABLE_PATH"
        );
    });
}

#[test]
fn inaccessible_explicit_paths_and_tool_targets_fail_closed() {
    with_locked_directory(|root, _, target| {
        let target = target.to_path_buf();
        let policy = workspace_with_ambient_path(root, &target);
        let restricted = policy.clone().with_unreadable_paths(vec![target.clone()]);
        let error = restricted.unreadable_path_variants(root).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert!(error.to_string().contains(target.to_str().unwrap()));

        let config = SandboxToml::parse("denyRead = ['physical/locked/socket']", root).unwrap();
        let error = config.policy().unreadable_path_variants(root).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);

        let policy = ExecutionPolicy::new(policy, root);
        assert_eq!(
            policy
                .resolve("read", &read(&target))
                .denial()
                .unwrap()
                .code,
            "PATH_UNRESOLVED"
        );
        assert_eq!(
            policy.check_write_path(&target).unwrap_err().code,
            "PATH_UNRESOLVED"
        );
    });
}

fn read(path: &PathBuf) -> ToolInput<'_> {
    ToolInput::FileRead {
        paths: std::slice::from_ref(path),
    }
}
