//! The updater must distinguish intentionally linked entry points from
//! damaged legacy archives. Exercise staging without invoking any downloads.

use super::*;

#[test]
fn marked_package_creates_real_aliases_and_preserves_legacy_validation() {
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path().join("input");
    let release = scratch.path().join("release");
    let other = scratch.path().join("other");
    fs::create_dir(&input).unwrap();
    fs::write(input.join(BINARY), "multicall").unwrap();
    let stage =
        |destination: &Path| stage_release(&input, "kiana-v1.0.0-linux-x86_64.tar.gz", destination);
    let marker = input.join("KIANA-MULTICALL");
    assert!(
        stage(&release)
            .unwrap_err()
            .to_string()
            .contains(RPC_BINARY)
    );
    fs::write(&marker, "damaged").unwrap();
    assert!(stage(&release).is_err());
    fs::write(&marker, "kiana-rpc\nkiana-host\n").unwrap();
    stage(&release).unwrap();
    fs::write(release.join(".archive-sha256"), "digest").unwrap();
    stage(&other).unwrap();
    validate_release(&release, &other, "digest").unwrap();
    let bin = release.join("bin");
    assert!(!bin.join(CODEX_BINARY).exists());
    fs::write(bin.join(BINARY), "changed").unwrap();
    for alias in [RPC_BINARY, HOST_BINARY] {
        assert_eq!(fs::read_to_string(bin.join(alias)).unwrap(), "changed");
    }
    assert!(validate_release(&release, &other, "digest").is_err());
    fs::write(input.join(RPC_BINARY), "duplicate").unwrap();
    assert!(stage(&scratch.path().join("duplicate")).is_err());
}

#[cfg(unix)]
#[test]
fn optional_package_cannot_replace_the_primary_program() {
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path().join("input");
    let staging = scratch.path().join("stage");
    let release = staging.join("release");
    let binary = release.join("bin").join(BINARY);
    fs::create_dir(&input).unwrap();
    fs::create_dir_all(release.join("bin")).unwrap();
    fs::write(&binary, "primary").unwrap();
    fs::write(input.join(BINARY), "foreign").unwrap();
    for file in CODEX_METADATA.into_iter().chain([CODEX_BINARY]) {
        fs::write(input.join(file), file).unwrap();
    }
    let name = "kiana-codex-v1.0.0-linux-x86_64.tar.gz";
    let archive = scratch.path().join(name);
    assert!(
        Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(input)
            .arg(".")
            .env("COPYFILE_DISABLE", "1")
            .status()
            .unwrap()
            .success()
    );
    let bytes = fs::read(archive).unwrap();
    stage_optional_client(&staging, name, &bytes, &release).unwrap();
    assert_eq!(fs::read_to_string(binary).unwrap(), "primary");
    assert_eq!(
        fs::read_to_string(release.join(OPTIONAL_CLIENT_MARKER)).unwrap(),
        crate::sha256_hex(&bytes)
    );
    for file in CODEX_METADATA.into_iter().chain([CODEX_BINARY]) {
        assert_eq!(
            fs::read_to_string(release.join("bin").join(file)).unwrap(),
            file
        );
    }
}
