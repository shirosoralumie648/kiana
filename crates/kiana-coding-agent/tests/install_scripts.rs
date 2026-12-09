use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const POWERSHELL: &str = include_str!("../../../scripts/install.ps1");
const PUBLIC_KEY_ENV: &str = "KIANA_RELEASE_PUBLIC_KEY";

fn run_installer(mut command: Command, assets: &Path, root: &Path, key: Option<&str>) -> Output {
    let base = url::Url::from_directory_path(assets).unwrap();
    command
        .env("KIANA_INSTALL_ROOT", root)
        .env("KIANA_INSTALL_BASE_URL", base.as_str());
    if let Some(key) = key {
        command.env(PUBLIC_KEY_ENV, key);
    } else {
        command.env_remove(PUBLIC_KEY_ENV);
    }
    command.output().unwrap()
}

fn assert_success(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn install_with_signature_checks(
    assets: &Path,
    archive: &str,
    install: impl Fn(&Path, &str) -> Output,
) {
    let archive_path = assets.join(archive);
    let digest = hex::encode(Sha256::digest(fs::read(&archive_path).unwrap()));
    let checksums = assets.join("SHA256SUMS");
    fs::write(&checksums, format!("{digest}  {archive}\n")).unwrap();
    let manifest = assets.join("manifest.json");
    let manifest_bytes = kiana_json::stringify_native_pretty(
        &serde_json::json!({
            "schemaVersion": 1,
            "version": "v0.0.1",
            "keyId": "fixture-release-key",
            "artifacts": { (archive): digest },
            "distribution": { (archive): digest },
        }),
        2,
    ) + "\n";
    fs::write(&manifest, &manifest_bytes).unwrap();
    let key = SigningKey::from_bytes(&[73; 32]);
    let public_key = hex::encode(key.verifying_key().to_bytes());
    let signature = assets.join("manifest.json.sig");
    let signature_bytes = key.sign(manifest_bytes.as_bytes()).to_bytes();
    fs::write(&signature, signature_bytes).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("installation");
    assert_success(install(&root, &public_key));
    assert!(root.join("current").exists());

    let root = dir.path().join("rejected");
    let assert_rejected = |key, message: &str| {
        let output = install(&root, key);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.to_lowercase().contains(message), "{stderr}");
        assert!(!root.exists());
    };
    assert_rejected("invalid-key", "kiana_release_public_key");

    fs::write(&manifest, format!("{manifest_bytes} ")).unwrap();
    assert_rejected(&public_key, "signature verification failed");

    let malformed_manifest = br#"{"schemaVersion":"1","artifacts":{}}"#;
    fs::write(&manifest, malformed_manifest).unwrap();
    fs::write(&signature, key.sign(malformed_manifest).to_bytes()).unwrap();
    assert_rejected(&public_key, "invalid signed release manifest schema");
    fs::write(&manifest, manifest_bytes).unwrap();

    fs::write(&signature, &signature_bytes[..63]).unwrap();
    assert_rejected(&public_key, "raw 64-byte ed25519 signature");
    fs::write(&signature, signature_bytes).unwrap();

    let replaced_archive = b"the archive and its unsigned checksum were both replaced";
    let replaced_digest = hex::encode(Sha256::digest(replaced_archive));
    fs::write(&archive_path, replaced_archive).unwrap();
    fs::write(&checksums, format!("{replaced_digest}  {archive}\n")).unwrap();
    assert_rejected(
        &public_key,
        "sha256sums does not match the signed release manifest",
    );
}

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
        PUBLIC_KEY_ENV,
        "pkeyutl -verify -rawin",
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

#[test]
#[ignore = "requires PowerShell and OpenSSL with Ed25519 support"]
fn powershell_verifies_signed_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path();
    let archive = "kiana-v0.0.1-windows-x86_64.zip";
    let payload = assets.join("kiana.exe");
    fs::write(&payload, b"test executable").unwrap();
    assert_success(
        Command::new("pwsh")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Compress-Archive -LiteralPath $env:KIANA_TEST_PAYLOAD -DestinationPath $env:KIANA_TEST_ARCHIVE -ErrorAction Stop",
            ])
            .env("KIANA_TEST_PAYLOAD", payload)
            .env("KIANA_TEST_ARCHIVE", assets.join(archive))
            .output()
            .unwrap(),
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.ps1");
    install_with_signature_checks(assets, archive, |root, key| {
        let mut command = Command::new("pwsh");
        command
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&script)
            .args(["-Version", "0.0.1"]);
        run_installer(command, assets, root, Some(key))
    });
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod bash {
    use super::*;
    use std::path::PathBuf;

    fn local_assets() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/install")
    }

    fn install_from(assets: &Path, root: &Path, version: &str, key: Option<&str>) -> Output {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut command = Command::new("bash");
        command
            .arg(repo.join("scripts/install.sh"))
            .args(["--version", version]);
        run_installer(command, assets, root, key)
    }

    fn install(root: &Path, version: &str) -> Output {
        install_from(&local_assets(), root, version, None)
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
        assert_success(install(root, "0.0.1"));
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
    fn install_sh_verifies_signed_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path();
        let archive = "kiana-0.0.1-linux-x64.tar.gz";
        fs::copy(local_assets().join(archive), assets.join(archive)).unwrap();
        install_with_signature_checks(assets, archive, |root, key| {
            install_from(assets, root, "0.0.1", Some(key))
        });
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
