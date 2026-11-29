use std::fs;

use kiana_coding_agent::install_context::InstallMethod;
use kiana_coding_agent::self_update::action::UpdateAction;

#[test]
fn matrix() {
    use InstallMethod::*;
    let rows = [Standalone, Npm, Bun, Pnpm, VitePlus, Brew, Other].map(|method| {
        format!(
            "{}: {}",
            method.as_str(),
            UpdateAction::from_install_context(method, " v1.2.3-rc.1+build.2 ")
                .unwrap()
                .command_str()
        )
    });
    insta::assert_snapshot!("matrix", rows.join("\n"));
}

#[test]
fn rejects_unsafe_version() {
    for version in [
        "1.2.3; rm -rf /",
        "vV1.2.3",
        "vv1.2.3",
        "1.2",
        "1.2.3\n--force",
        "1.2.3+$(id)",
        "1.2.3/../../",
    ] {
        assert!(UpdateAction::from_install_context(InstallMethod::Npm, version).is_err());
    }
}

#[test]
fn detects_package_install_methods() {
    use InstallMethod::*;
    for (path, method) in [
        ("/x/node_modules/@earendil-works/kiana-coding-agent", Npm),
        ("/x/.bun/install/global/node_modules/kiana", Bun),
        ("/x/.pnpm/kiana/node_modules/kiana", Pnpm),
        ("/x/opt/homebrew/Cellar/kiana/1.2.3/bin", Brew),
        ("/x/.vite-plus/node_modules/kiana", VitePlus),
        ("/src/target/release", Other),
    ] {
        assert_eq!(InstallMethod::from_paths(path.as_ref(), None), method);
    }
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("releases/1.2.3/bin")).unwrap();
    assert_eq!(
        InstallMethod::from_paths(&temp.path().join("releases/1.2.3/bin"), None),
        Other
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("releases/1.2.3", temp.path().join("current")).unwrap();
        assert_eq!(
            InstallMethod::from_paths(&temp.path().join("releases/1.2.3/bin"), None),
            Standalone
        );
    }
}
