use std::fs;

use ed25519_dalek::{Signer, SigningKey};
use kiana_desktop_core::update_policy::{
    Ed25519SignatureVerifier, SignatureVerifier, StagedUpdate, UpdateError, UpdateManifest,
    UpdatePolicy, UpdateStageStatus,
};
use sha2::{Digest, Sha256};

const TARGET: &str = "x86_64-unknown-linux-gnu";
const SOURCE: &str = "https://releases.example.test/desktop";
const ARTIFACT: &[u8] = b"signed replacement binary";

fn policy() -> UpdatePolicy {
    UpdatePolicy {
        https_hosts: vec!["releases.example.test".into()],
        target_triple: TARGET.into(),
        component: "kiana-host".into(),
        ..Default::default()
    }
}

fn signed_manifest(
    version: &str,
    artifact: &[u8],
    key_id: &str,
    key: &SigningKey,
) -> UpdateManifest {
    let mut manifest = UpdateManifest {
        version: version.into(),
        source: SOURCE.into(),
        sha256: hex::encode(Sha256::digest(artifact)),
        signature: String::new(),
        kill_switch: false,
        target_triple: TARGET.into(),
        component: "kiana-host".into(),
        key_id: key_id.into(),
    };
    manifest.signature = hex::encode(key.sign(&manifest.signing_bytes()).to_bytes());
    manifest
}

#[test]
fn ed25519_accepts_rotating_keys_and_rejects_payload_tampering() {
    let old = SigningKey::from_bytes(&[1; 32]);
    let new = SigningKey::from_bytes(&[2; 32]);
    let keys = [
        ("old", old.verifying_key().to_bytes()),
        ("new", new.verifying_key().to_bytes()),
    ];
    let verifier = Ed25519SignatureVerifier::new(keys).unwrap();
    let old_release = signed_manifest("2.0.0", ARTIFACT, "old", &old);
    let new_release = signed_manifest("2.0.0", ARTIFACT, "new", &new);
    let policy = policy();
    for release in [&old_release, &new_release] {
        assert!(
            policy
                .stage("1.0.0", release.clone(), ARTIFACT.to_vec(), &verifier)
                .is_ok()
        );
        for current in ["2.0.0", "2.0.0+rebuild"] {
            let staged = policy
                .stage(current, release.clone(), ARTIFACT.to_vec(), &verifier)
                .unwrap();
            assert_eq!(staged.status(), UpdateStageStatus::AlreadyUpToDate);
            assert_eq!(staged.manifest().version, "2.0.0");
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("not-present");
            staged.install(&target, |_| unreachable!()).unwrap();
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }
    let newer_verifier = Ed25519SignatureVerifier::new([keys[1]]).unwrap();
    assert!(!newer_verifier.verify(&old_release.signing_bytes(), &old_release.signature));

    let mutators: [fn(&mut UpdateManifest); 7] = [
        |manifest| manifest.version = "3.0.0".into(),
        |manifest| manifest.source = "https://releases.example.test/host".into(),
        |manifest| manifest.sha256 = "ff".repeat(32),
        |manifest| manifest.kill_switch = true,
        |manifest| manifest.target_triple = "aarch64-apple-darwin".into(),
        |manifest| manifest.component = "kiana-desktop".into(),
        |manifest| manifest.key_id = "new".into(),
    ];
    for tamper in mutators {
        let mut invalid = old_release.clone();
        tamper(&mut invalid);
        assert!(!verifier.verify(&invalid.signing_bytes(), &invalid.signature));
    }
    assert!(matches!(
        policy.stage(
            "1.0.0",
            old_release.clone(),
            b"different binary".to_vec(),
            &verifier
        ),
        Err(UpdateError::Digest)
    ));
    let other_target = UpdatePolicy {
        target_triple: "aarch64-apple-darwin".into(),
        ..policy.clone()
    };
    let other_component = UpdatePolicy {
        component: "kiana-desktop".into(),
        ..policy
    };
    for policy in [other_target, other_component] {
        assert!(matches!(
            policy.stage("1.0.0", old_release.clone(), ARTIFACT.to_vec(), &verifier),
            Err(UpdateError::Binding)
        ));
    }
}

#[test]
fn ed25519_rejects_invalid_key_sets_and_signatures() {
    let key = SigningKey::from_bytes(&[3; 32]);
    let public = key.verifying_key().to_bytes();
    for bytes in [&public[..31], &[0; 33], &[0; 32]] {
        assert!(Ed25519SignatureVerifier::new([("current", bytes)]).is_err());
    }
    assert!(Ed25519SignatureVerifier::new([("", public)]).is_err());
    assert!(Ed25519SignatureVerifier::new([("key", public), ("key", public)]).is_err());

    let verifier = Ed25519SignatureVerifier::new([("current", public)]).unwrap();
    let release = signed_manifest("2.0.0", ARTIFACT, "current", &key);
    let bytes = release.signing_bytes();
    let noncanonical = format!("{}{}", &release.signature[..64], "ff".repeat(32));
    for invalid in [
        "".to_owned(),
        "00".repeat(63),
        "00".repeat(65),
        "zz".repeat(64),
        noncanonical,
        "00".repeat(64),
    ] {
        assert!(!verifier.verify(&bytes, &invalid));
    }
    let unknown = signed_manifest("2.0.0", ARTIFACT, "unknown", &key);
    assert!(!verifier.verify(&unknown.signing_bytes(), &unknown.signature));
    let wrong_key = signed_manifest(
        "2.0.0",
        ARTIFACT,
        "current",
        &SigningKey::from_bytes(&[4; 32]),
    );
    assert!(!verifier.verify(&wrong_key.signing_bytes(), &wrong_key.signature));
}

#[test]
fn legacy_manifests_deserialize_but_cannot_bypass_binding() {
    let legacy: UpdateManifest = serde_json::from_str(
        r#"{
        "version":"2.0.0","source":"https://releases.example.test/desktop",
        "sha256":"00","signature":"00"
    }"#,
    )
    .unwrap();
    assert!(legacy.target_triple.is_empty());
    assert!(legacy.component.is_empty());
    assert!(legacy.key_id.is_empty());
    assert!(!legacy.kill_switch);
    let key = SigningKey::from_bytes(&[5; 32]);
    let verifier =
        Ed25519SignatureVerifier::new([("current", key.verifying_key().to_bytes())]).unwrap();
    assert!(matches!(
        policy().stage("1.0.0", legacy, ARTIFACT.to_vec(), &verifier),
        Err(UpdateError::Binding)
    ));
}

#[cfg(unix)]
#[test]
fn local_sources_allow_spaces_inside_the_configured_root() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Release Artifacts");
    fs::create_dir(&root).unwrap();
    let artifact = root.join("desktop binary");
    fs::write(&artifact, ARTIFACT).unwrap();
    let outside = dir.path().join("outside binary");
    fs::write(&outside, ARTIFACT).unwrap();
    symlink(&outside, root.join("escape link")).unwrap();
    let policy = UpdatePolicy {
        local_root: Some(root.clone()),
        ..policy()
    };
    let raw = format!("file://{}", artifact.display());
    assert!(policy.validate_source(&raw).is_ok());
    assert!(policy.validate_source(&raw.replace(' ', "%20")).is_ok());
    for invalid in [
        format!("file://{}/../outside binary", root.display()),
        format!("file://{}/escape link", root.display()),
        format!("file://{}%2fdesktop binary", root.display()),
        format!("{raw}?query"),
        format!("{raw}%00"),
        "https://releases.example.test/desktop binary".into(),
    ] {
        assert!(policy.validate_source(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn installs_serialize_and_reject_a_staged_release_older_than_the_commit() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("host");
    fs::write(&target, b"baseline").unwrap();
    let key = SigningKey::from_bytes(&[6; 32]);
    let verifier =
        Ed25519SignatureVerifier::new([("current", key.verifying_key().to_bytes())]).unwrap();
    let stage = |version, artifact: &[u8]| {
        policy()
            .stage(
                "1.0.0",
                signed_manifest(version, artifact, "current", &key),
                artifact.to_vec(),
                &verifier,
            )
            .unwrap()
    };
    let stale = stage("2.0.0", b"previous release");
    let same_release = stage("3.0.0+rebuild", b"same precedence, different build");
    let concurrent = stage("4.0.0", b"concurrent release");
    stage("3.0.0", ARTIFACT)
        .install(&target, |path| {
            assert_eq!(fs::read(path).unwrap(), ARTIFACT);
            assert!(matches!(
                concurrent.install(path, |_| unreachable!()),
                Err(UpdateError::Io(_))
            ));
            true
        })
        .unwrap();
    assert!(matches!(
        stale.install(&target, |_| unreachable!()),
        Err(UpdateError::Downgrade)
    ));
    same_release.install(&target, |_| unreachable!()).unwrap();
    assert_eq!(fs::read(&target).unwrap(), ARTIFACT);
    assert!(!dir.path().join("host.update-backup").exists());
    assert!(matches!(
        stage("4.0.0", b"unhealthy release").install(&target, |_| false),
        Err(UpdateError::HealthCheck)
    ));
    assert_eq!(fs::read(&target).unwrap(), ARTIFACT);
    stage("4.0.0", b"retry succeeds")
        .install(&target, |_| true)
        .unwrap();
}

#[test]
fn recovery_keeps_a_committed_update_and_restores_a_missing_target() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("host");
    let backup = dir.path().join("host.update-backup");
    fs::write(&target, b"baseline").unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    let verifier =
        Ed25519SignatureVerifier::new([("current", key.verifying_key().to_bytes())]).unwrap();
    policy()
        .stage(
            "1.0.0",
            signed_manifest("2.0.0", ARTIFACT, "current", &key),
            ARTIFACT.to_vec(),
            &verifier,
        )
        .unwrap()
        .install(&target, |_| true)
        .unwrap();

    fs::write(&backup, b"baseline").unwrap();
    assert!(StagedUpdate::recover_interrupted(&target).unwrap());
    assert_eq!(fs::read(&target).unwrap(), ARTIFACT);
    assert!(!backup.exists());

    fs::rename(&target, &backup).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert!(StagedUpdate::recover_interrupted(&target).unwrap());
    assert_eq!(fs::read(&target).unwrap(), ARTIFACT);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    assert!(!StagedUpdate::recover_interrupted(&target).unwrap());
}

#[test]
fn invalid_published_bytes_roll_back_and_failed_restore_retains_the_backup() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("host");
    let backup = dir.path().join("host.update-backup");
    fs::write(&target, b"baseline").unwrap();
    let key = SigningKey::from_bytes(&[8; 32]);
    let verifier =
        Ed25519SignatureVerifier::new([("current", key.verifying_key().to_bytes())]).unwrap();
    let stage = || {
        policy()
            .stage(
                "1.0.0",
                signed_manifest("2.0.0", ARTIFACT, "current", &key),
                ARTIFACT.to_vec(),
                &verifier,
            )
            .unwrap()
    };
    assert!(matches!(
        stage().install(&target, |path| {
            fs::write(path, b"modified after publication").unwrap();
            true
        }),
        Err(UpdateError::Digest)
    ));
    assert_eq!(fs::read(&target).unwrap(), b"baseline");
    assert!(!backup.exists());

    assert!(matches!(
        stage().install(&target, |path| {
            fs::remove_file(path).unwrap();
            fs::create_dir(path).unwrap();
            false
        }),
        Err(UpdateError::Rollback(_))
    ));
    assert_eq!(fs::read(&backup).unwrap(), b"baseline");
    assert!(matches!(
        stage().install(&target, |_| unreachable!()),
        Err(UpdateError::PendingBackup)
    ));
    fs::remove_dir(&target).unwrap();
    assert!(StagedUpdate::recover_interrupted(&target).unwrap());
    assert_eq!(fs::read(&target).unwrap(), b"baseline");
    assert!(!backup.exists());
}
