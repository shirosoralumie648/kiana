use std::process::Command;

const POWERSHELL: &str = include_str!("../../../scripts/install.ps1");

#[test]
fn powershell_tokens() {
    for token in [
        "SHA256",
        "install.lock",
        "Expand-Archive",
        "releases",
        "current",
        "[0-9A-Za-z-]",
        "0|[1-9][0-9]*",
    ] {
        assert!(POWERSHELL.contains(token), "missing {token}");
    }
}

#[test]
#[ignore = "requires PowerShell"]
fn powershell_parses() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.ps1");
    let result = Command::new("pwsh")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "$tokens = $null; $errors = $null; [System.Management.Automation.Language.Parser]::ParseFile($env:KIANA_TEST_SCRIPT, [ref]$tokens, [ref]$errors) | Out-Null; if ($errors.Count) { $errors | Write-Error; exit 1 }"])
        .env("KIANA_TEST_SCRIPT", path).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod bash {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn install(root: &Path, version: &str) -> std::process::Output {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/install");
        let base = url::Url::from_directory_path(fixture).unwrap();
        Command::new("bash")
            .arg(repo.join("scripts/install.sh"))
            .args(["--version", version])
            .env("KIANA_INSTALL_ROOT", root)
            .env("KIANA_INSTALL_BASE_URL", base.as_str())
            .output()
            .unwrap()
    }

    fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn scan(root: &Path, path: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in fs::read_dir(path).unwrap().map(Result::unwrap) {
                let path = entry.path();
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    scan(root, &path, files);
                } else {
                    let bytes = if kind.is_symlink() {
                        fs::read_link(&path)
                            .unwrap()
                            .as_os_str()
                            .as_encoded_bytes()
                            .to_owned()
                    } else {
                        fs::read(&path).unwrap()
                    };
                    files.push((path.strip_prefix(root).unwrap().to_owned(), bytes));
                }
            }
        }
        let mut files = Vec::new();
        if root.is_dir() {
            scan(root, root, &mut files);
        }
        files.sort();
        files
    }

    fn check_install(root: &Path) {
        let result = install(root, "0.0.1");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[test]
    fn install_sh_local_manifest() {
        let dir = tempfile::tempdir().unwrap();
        check_install(dir.path());
        assert!(dir.path().join("releases/0.0.1/bin/CHANGELOG.md").is_file());
        let result = Command::new(dir.path().join("current/bin/kiana"))
            .arg("--version")
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("0.0.1"));
    }

    #[test]
    fn install_sh_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        check_install(dir.path());
        let before = tree(dir.path());
        check_install(dir.path());
        assert_eq!(tree(dir.path()), before);
    }

    #[test]
    fn install_sh_unknown_version_fails_clean() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("installation");
        assert!(!install(&root, "9.0.0").status.success());
        assert!(tree(&root).is_empty());
    }

    #[test]
    fn install_sh_uncreatable_prefix_fails_clean() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("regular-file");
        fs::write(&file, "sentinel").unwrap();
        let before = tree(dir.path());
        assert!(!install(&file.join("sub"), "0.0.1").status.success());
        assert_eq!(tree(dir.path()), before);
    }
}
