use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const POWERSHELL: &str = include_str!("../../../scripts/install.ps1");
const PUBLIC_KEY_ENV: &str = "KIANA_RELEASE_PUBLIC_KEY";
const CODEX_METADATA: [&str; 3] = ["CODEX-LICENSE", "CODEX-NOTICE", "CODEX-REVISION"];

/// The self-update tests in `kiana-coding-agent` read the same files.
fn sample_release() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../kiana-coding-agent/tests/fixtures/dist")
}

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

fn write_checksums(assets: &Path, archive: &str) {
    let digest = hex::encode(Sha256::digest(fs::read(assets.join(archive)).unwrap()));
    fs::write(assets.join("SHA256SUMS"), format!("{digest}  {archive}\n")).unwrap();
}

fn check_codex_bundle(
    assets: &Path,
    payload: &Path,
    installer: impl Fn() -> Command,
    package: impl Fn(),
    windows: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("installation");
    let install = || run_installer(installer(), assets, &root, None);
    let client = if windows {
        "kiana-codex.exe"
    } else {
        "kiana-codex"
    };
    fs::copy(
        payload.join(if windows { "kiana.exe" } else { "kiana" }),
        payload.join(client),
    )
    .unwrap();
    package();
    let output = install();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("CODEX-LICENSE"));
    assert!(!root.exists());

    for name in CODEX_METADATA {
        fs::write(payload.join(name), name).unwrap();
    }
    package();
    assert_success(install());
    assert_success(install());
    let bin = root.join("releases/0.0.1/bin");
    for name in CODEX_METADATA.into_iter().chain([client]) {
        assert_eq!(
            fs::read(bin.join(name)).unwrap(),
            fs::read(payload.join(name)).unwrap()
        );
    }
    let launcher = root.join(if windows {
        "bin/kiana-codex.cmd"
    } else {
        "bin/kiana-codex"
    });
    if windows {
        assert!(
            fs::read_to_string(&launcher)
                .unwrap()
                .contains("kiana-codex.exe")
        );
    } else {
        assert_success(Command::new(&launcher).output().unwrap());
    }
    let old_assets = sample_release();
    if windows || cfg!(any(target_arch = "x86_64", target_os = "macos")) {
        assert_success(run_installer(installer(), &old_assets, &root, None));
        assert!(launcher.symlink_metadata().is_err());
        assert!(bin.join(client).is_file());
        assert_success(install());
        assert!(launcher.is_file());
    }
    fs::write(bin.join("CODEX-NOTICE"), "modified").unwrap();
    let output = install();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("CODEX-NOTICE"));
    let mut uninstall = installer();
    uninstall.arg(if windows { "-Uninstall" } else { "--uninstall" });
    assert_success(run_installer(uninstall, assets, &root, None));
    assert!(launcher.symlink_metadata().is_err());
    assert!(!bin.exists());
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
        "-Uninstall",
        "Get-LauncherText",
        "kiana-codex",
        "CODEX-LICENSE",
        "CODEX-NOTICE",
        "CODEX-REVISION",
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

#[test]
#[ignore = "requires PowerShell"]
fn powershell_installs_complete_codex_bundle() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path();
    let archive = "kiana-v0.0.1-windows-x86_64.zip";
    let payload = assets.join(archive.trim_end_matches(".zip"));
    fs::create_dir(&payload).unwrap();
    for binary in ["kiana.exe", "kiana-rpc.exe", "kiana-host.exe"] {
        fs::write(payload.join(binary), binary).unwrap();
    }
    let installer = || {
        let mut command = Command::new("pwsh");
        command
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.ps1"));
        command
    };
    let package = || {
        assert_success(
            Command::new("pwsh")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Compress-Archive -LiteralPath $env:KIANA_TEST_PAYLOAD -DestinationPath $env:KIANA_TEST_ARCHIVE -Force -ErrorAction Stop",
                ])
                .env("KIANA_TEST_PAYLOAD", &payload)
                .env("KIANA_TEST_ARCHIVE", assets.join(archive))
                .output()
                .unwrap(),
        );
        write_checksums(assets, archive);
    };
    check_codex_bundle(assets, &payload, installer, package, true);
}

#[test]
#[ignore = "requires PowerShell"]
fn powershell_uninstalls_managed_entries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let assets = sample_release();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.ps1");
    let mut install = Command::new("pwsh");
    install
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(&script);
    assert_success(run_installer(install, &assets, root, None));
    fs::write(root.join("settings.json"), "{}").unwrap();
    for binary in ["kiana", "kiana-rpc", "kiana-host"] {
        fs::copy(
            root.join(format!("releases/1.0.1/bin/{binary}.exe")),
            root.join(format!("bin/{binary}.exe")),
        )
        .unwrap();
    }
    assert_success(
        Command::new("pwsh")
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(script)
            .arg("-Uninstall")
            .env("KIANA_INSTALL_ROOT", root)
            .output()
            .unwrap(),
    );
    assert!(fs::read_dir(root.join("bin")).unwrap().next().is_none());
    assert!(!root.join("releases").exists());
    assert!(!root.join("current").exists());
    assert!(root.join("settings.json").is_file());
}

#[cfg(all(
    any(target_os = "linux", target_os = "macos"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod bash {
    use super::*;
    use kiana_core::file_lock::FileLock;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    fn archive_name() -> String {
        let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => "linux-x64",
            ("linux", "aarch64") => "linux-arm64",
            ("macos", "x86_64") => "darwin-x64",
            ("macos", "aarch64") => "darwin-arm64",
            _ => unreachable!(),
        };
        format!("kiana-0.0.1-{platform}.tar.gz")
    }

    fn local_assets() -> tempfile::TempDir {
        make_assets(&archive_name())
    }

    fn make_assets(name: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let payload = dir.path().join("payload");
        fs::create_dir(&payload).unwrap();
        for binary in ["kiana", "kiana-rpc", "kiana-host"] {
            let path = payload.join(binary);
            fs::write(&path, "#!/bin/sh\nprintf '0.0.1\\n'\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(payload.join("CHANGELOG.md"), "# Kiana 0.0.1\n").unwrap();
        package(dir.path(), name);
        dir
    }

    fn package(assets: &Path, name: &str) {
        assert_success(
            Command::new("tar")
                .arg("-czf")
                .arg(assets.join(name))
                .arg("-C")
                .arg(assets.join("payload"))
                .arg(".")
                .env("COPYFILE_DISABLE", "1")
                .output()
                .unwrap(),
        );
        write_checksums(assets, name);
    }

    fn installer() -> Command {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut command = Command::new("/bin/bash");
        command.arg(repo.join("scripts/install.sh"));
        command
    }

    fn install_from(assets: &Path, root: &Path, version: &str, key: Option<&str>) -> Output {
        let mut command = installer();
        command.args(["--version", version]);
        run_installer(command, assets, root, key)
    }

    fn install(root: &Path, version: &str) -> Output {
        install_from(local_assets().path(), root, version, None)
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
        assert!(
            dir.path()
                .join("bin/kiana-codex")
                .symlink_metadata()
                .is_err()
        );
        assert!(dir.path().join("releases/0.0.1/bin/CHANGELOG.md").is_file());
        let result = Command::new(dir.path().join("current/bin/kiana"))
            .arg("--version")
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("0.0.1"));
    }

    #[test]
    fn install_sh_installs_complete_codex_bundle() {
        let dir = local_assets();
        let assets = dir.path();
        check_codex_bundle(
            assets,
            &assets.join("payload"),
            installer,
            || package(assets, &archive_name()),
            false,
        );
    }

    #[test]
    fn install_sh_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        // A second tar invocation can change timestamps. Reinstall the exact published
        // bytes so this tests idempotence without bypassing the archive digest check.
        let assets = local_assets();
        let reinstall = || install_from(assets.path(), dir.path(), "0.0.1", None);
        assert_success(reinstall());
        let before = tree(dir.path());
        assert_success(reinstall());
        assert_eq!(tree(dir.path()), before);

        let program = dir.path().join("releases/0.0.1/bin/kiana");
        fs::write(&program, b"modified").unwrap();
        let result = reinstall();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("existing release differs"));
        assert_eq!(fs::read(&program).unwrap(), b"modified");
    }

    #[test]
    fn install_sh_verifies_signed_manifest() {
        let dir = local_assets();
        let assets = dir.path();
        install_with_signature_checks(assets, &archive_name(), |root, key| {
            install_from(assets, root, "0.0.1", Some(key))
        });
    }

    #[test]
    fn install_sh_uninstalls_only_managed_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        check_install(root);
        fs::write(root.join("bin/other"), b"other").unwrap();
        fs::write(root.join("settings.json"), b"{}").unwrap();
        let uninstall = || {
            let mut script = installer();
            script
                .arg("--uninstall")
                .env("KIANA_INSTALL_ROOT", root)
                .env("KIANA_INSTALL_BASE_URL", "invalid")
                .env(PUBLIC_KEY_ENV, "invalid");
            script
        };
        let original = tree(root);
        assert_success(uninstall().arg("--dry-run").output().unwrap());
        assert_eq!(tree(root), original);
        assert_success(uninstall().output().unwrap());
        assert_success(uninstall().output().unwrap());
        assert_eq!(fs::read(root.join("bin/other")).unwrap(), b"other");
        assert_eq!(fs::read(root.join("settings.json")).unwrap(), b"{}");
        assert!(!root.join("releases").exists());
        assert!(root.join("current").symlink_metadata().is_err());
        for name in ["kiana", "kiana-rpc", "kiana-host"] {
            assert!(root.join("bin").join(name).symlink_metadata().is_err());
        }
    }

    #[test]
    fn install_sh_uninstall_preserves_unmanaged_releases_and_staging_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        check_install(root);
        let foreign = [
            "releases/1.0.0/bin/kiana",
            "releases/notes/readme.txt",
            "bin/kiana.old",
            ".self-update-staging/other",
        ];
        for entry in foreign {
            let entry = root.join(entry);
            fs::create_dir_all(entry.parent().unwrap()).unwrap();
            fs::write(entry, "unrelated").unwrap();
        }
        assert_success(
            installer()
                .arg("--uninstall")
                .env("KIANA_INSTALL_ROOT", root)
                .output()
                .unwrap(),
        );
        assert!(!root.join("releases/0.0.1").exists());
        for entry in foreign {
            assert_eq!(fs::read(root.join(entry)).unwrap(), b"unrelated");
        }
    }

    #[test]
    fn install_sh_uninstall_preserves_conflicting_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        check_install(root);
        let conflicting = root.join("bin/kiana-host");
        fs::remove_file(&conflicting).unwrap();
        fs::write(&conflicting, "unmanaged").unwrap();
        let before = tree(root);
        let output = installer()
            .arg("--uninstall")
            .env("KIANA_INSTALL_ROOT", root)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("unexpected launcher"));
        assert_eq!(tree(root), before);
    }

    fn command_path(name: &str) -> PathBuf {
        let output = Command::new("/bin/bash")
            .args(["-c", "command -v \"$1\"", "test", name])
            .output()
            .unwrap();
        assert!(output.status.success(), "missing {name}");
        PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
    }

    #[test]
    fn install_sh_libressl_fallback_writes_octal_der_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let commands = dir.path().join("commands");
        let brew = dir.path().join("brew keg");
        fs::create_dir(&commands).unwrap();
        fs::create_dir_all(brew.join("bin")).unwrap();
        for (path, lines) in [
            (
                commands.join("uname"),
                "if [ \"$1\" = -s ]; then echo Darwin; else echo x86_64; fi",
            ),
            (
                commands.join("openssl"),
                "echo 'LibreSSL pkeyutl options: -verify -pubin' >&2",
            ),
            (
                commands.join("brew"),
                "printf '%s\\n' \"$TEST_BREW_PREFIX\"",
            ),
            (
                brew.join("bin/openssl"),
                "if [ \"$2\" = -help ]; then echo -rawin; else cp \"$8\" \"$TEST_DER\"; fi",
            ),
        ] {
            fs::write(&path, format!("#!/bin/sh\n{lines}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let archive = "kiana-0.0.1-darwin-x64.tar.gz";
        let assets = make_assets(archive);
        let digest = hex::encode(Sha256::digest(
            fs::read(assets.path().join(archive)).unwrap(),
        ));
        let manifest = kiana_json::stringify_native(&serde_json::json!({
            "schemaVersion": 1, "version": "0.0.1", "artifacts": { (archive): digest },
        }));
        fs::write(assets.path().join("manifest.json"), manifest).unwrap();
        fs::write(assets.path().join("manifest.json.sig"), [0; 64]).unwrap();
        fs::write(assets.path().join(archive), "checksum mismatch fixture").unwrap();
        let der = dir.path().join("public.der");
        let public_key = hex::encode((0..32).map(|byte| byte * 8).collect::<Vec<u8>>());
        let path = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths([commands].into_iter().chain(std::env::split_paths(&path)))
            .unwrap();
        let mut command = installer();
        command
            .env("PATH", path)
            .env("TEST_BREW_PREFIX", brew)
            .env("TEST_DER", &der);
        let output = run_installer(
            command,
            assets.path(),
            &dir.path().join("root"),
            Some(&public_key),
        );
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("SHA256 mismatch"));
        assert_eq!(
            fs::read(der).unwrap(),
            hex::decode(format!("302a300506032b6570032100{public_key}")).unwrap()
        );
    }

    #[test]
    fn install_sh_python_lock_contends_with_rust() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("installation");
        check_install(&root);
        let path = dir.path().join("path-without-flock");
        fs::create_dir(&path).unwrap();
        for name in ["mkdir", "rm", "readlink", "python3"] {
            symlink(command_path(name), path.join(name)).unwrap();
        }
        let uninstall = || {
            installer()
                .arg("--uninstall")
                .env("KIANA_INSTALL_ROOT", &root)
                .env("PATH", &path)
                .output()
                .unwrap()
        };
        let lock = FileLock::try_acquire_exclusive(root.join("install.lock"))
            .unwrap()
            .unwrap();
        let blocked = uninstall();
        assert!(!blocked.status.success());
        assert!(String::from_utf8_lossy(&blocked.stderr).contains("installation lock"));
        assert!(root.join("releases").is_dir());
        assert!(!root.join("install.lock.d").exists());
        drop(lock);
        assert_success(uninstall());
        assert!(!root.join("releases").exists());
        assert!(root.join("install.lock").exists());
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
