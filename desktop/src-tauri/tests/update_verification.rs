use std::{
    fs::{self, File},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use kiana_desktop_shell::{
    commands::{Backend, CommandName},
    security::UpdateVerifier,
};
use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};
use serde_json::{Value, json};

const HOST: &str = "releases.example.test";
const TARGET: &str = "x86_64-unknown-linux-gnu";
const COMPONENT: &str = "kiana-desktop-shell";
const PUBLIC_KEY: &str = "d04ab232742bb4ab3a1368bd4615e4e6d0224ab71a016baf8520a332c9778737";
const SIGNATURE: &str = concat!(
    "4a24c86af26d4b5b3311af76b57c1562df8d2ad354ec214750a08e79c95c603e7",
    "963600aceeb310244c88b3a6e2b6917fe833e09676aa8f8a6a8a9f0bdeee00a",
);
// The same manifest signed with a different Ed25519 key.
const FORGED_SIGNATURE: &str = concat!(
    "60f936dbc7ff31a66ab56db72bdb0d0eae0877aad6f13cc77b1ef7a06e86581f2",
    "1556d8847260871b64f88f11bd463caa12a16b0c330516fd7147fa52a4d9c0e",
);

struct VerifyingBackend {
    verifier: UpdateVerifier,
    selection: Option<PathBuf>,
}

impl Backend for VerifyingBackend {
    fn update_verifier(&self) -> Result<&UpdateVerifier, ProtocolError> {
        Ok(&self.verifier)
    }

    fn pick_update_file(&self) -> Result<Option<PathBuf>, ProtocolError> {
        Ok(self.selection.clone())
    }
}

fn backend(selection: Option<PathBuf>) -> VerifyingBackend {
    VerifyingBackend {
        verifier: UpdateVerifier::from_config(
            "1.0.0",
            TARGET,
            &format!("fixture={PUBLIC_KEY}"),
            HOST,
        )
        .unwrap(),
        selection,
    }
}

fn package() -> Value {
    json!({
        "manifest": {
            "version": "2.0.0",
            "source": format!("https://{HOST}/kiana-desktop"),
            "sha256": "7c5f7ec4ead08ed20cdf6cbfd72aa516fbd5af7736db277d44d18801d6cda968",
            "signature": SIGNATURE,
            "target_triple": TARGET,
            "component": COMPONENT,
            "key_id": "fixture",
        },
        "artifact_hex": "4b69616e61205731392d533320746573742061727469666163740a",
    })
}

fn dispatch(backend: &impl Backend) -> Result<Value, ProtocolError> {
    CommandName::VerifyUpdatePackage
        .decode(json!({}))
        .map_err(ProtocolError::new)?
        .dispatch(backend)
}

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "kiana-update-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{error}"),
            }
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn verify_combined(package: &Value) -> Result<Value, ProtocolError> {
    let directory = Sandbox::new();
    let path = directory.0.join("combined.json");
    fs::write(&path, kiana_json::stringify(package)).unwrap();
    dispatch(&backend(Some(path)))
}

fn assert_rejected(result: Result<Value, ProtocolError>, code: ErrorCode, reason: &str) {
    let error = result.unwrap_err();
    assert_eq!(error.code, code);
    assert_eq!(
        error.data.as_deref(),
        Some(&json!({ "update_error": reason }))
    );
}

#[test]
fn valid_signature_and_digest_return_only_verified_metadata() {
    assert_eq!(
        verify_combined(&package()).unwrap(),
        json!({
            "state": "verified",
            "version": "2.0.0",
            "target_triple": TARGET,
            "component": COMPONENT,
            "key_id": "fixture",
        }),
    );
}

#[test]
fn can_verify_the_detached_manifest_and_bounds_the_installer_size() {
    let directory = Sandbox::new();
    let manifest = directory.0.join("installer.update.json");
    let installer = directory.0.join("installer");
    fs::write(&manifest, kiana_json::stringify(&package()["manifest"])).unwrap();
    let backend = backend(Some(manifest));
    assert_rejected(dispatch(&backend), ErrorCode::Invalid, "io");

    fs::write(&installer, b"Kiana W19-S3 test artifact\n").unwrap();
    assert_eq!(dispatch(&backend).unwrap()["state"], "verified");
    fs::write(&installer, b"tampered installer").unwrap();
    assert_rejected(dispatch(&backend), ErrorCode::Invalid, "digest");

    File::create(&installer)
        .unwrap()
        .set_len(128 * 1024 * 1024 + 1)
        .unwrap();
    assert_rejected(
        dispatch(&backend),
        ErrorCode::InvalidParams,
        "invalid_artifact",
    );
}

#[test]
fn combined_packages_allow_field_order_and_json_escapes() {
    let directory = Sandbox::new();
    let path = directory.0.join("combined.update.json");
    let package = package();
    let hex = package["artifact_hex"].as_str().unwrap();
    let manifest = kiana_json::stringify(&package["manifest"]);
    fs::write(
        &path,
        format!(
            "\u{feff}{{\"artifact_hex\":\"\\u0034{}\", \"manifest\":{manifest}}}\n",
            &hex[1..]
        ),
    )
    .unwrap();
    assert_eq!(dispatch(&backend(Some(path))).unwrap()["state"], "verified");
}

#[test]
fn ipc_selects_the_package_and_does_not_accept_path_or_payload_arguments() {
    assert_eq!(dispatch(&backend(None)).unwrap(), Value::Null);
    for args in [package(), json!({"path": "/tmp/installer.update.json"})] {
        assert_eq!(
            CommandName::VerifyUpdatePackage.decode(args).unwrap_err(),
            ErrorCode::InvalidParams,
        );
    }
}

#[test]
fn forged_unsigned_and_tampered_candidates_never_return_verified_metadata() {
    for signature in ["", FORGED_SIGNATURE] {
        let mut args = package();
        args["manifest"]["signature"] = json!(signature);
        assert_rejected(verify_combined(&args), ErrorCode::TokenInvalid, "signature");
    }
    let mut args = package();
    args["manifest"]["source"] = json!(format!("https://{HOST}/changed"));
    assert_rejected(verify_combined(&args), ErrorCode::TokenInvalid, "signature");
    let mut args = package();
    args["artifact_hex"] = json!("4142");
    assert_rejected(verify_combined(&args), ErrorCode::Invalid, "digest");
    for hex in ["zz", "f", "0a0"] {
        args["artifact_hex"] = json!(hex);
        assert_rejected(
            verify_combined(&args),
            ErrorCode::InvalidParams,
            "invalid_artifact",
        );
    }
}

#[test]
fn verification_rejects_outside_sources_wrong_bindings_and_disabled_releases() {
    for (field, value, code, reason) in [
        (
            "source",
            json!("https://attacker.example.test/kiana-desktop"),
            ErrorCode::CapabilityDenied,
            "source",
        ),
        (
            "target_triple",
            json!("aarch64-apple-darwin"),
            ErrorCode::CapabilityDenied,
            "binding",
        ),
        (
            "key_id",
            json!("untrusted"),
            ErrorCode::TokenInvalid,
            "signature",
        ),
        ("version", json!("0.5.0"), ErrorCode::Conflict, "downgrade"),
        (
            "kill_switch",
            json!(true),
            ErrorCode::FeatureDeferred,
            "disabled",
        ),
    ] {
        let mut args = package();
        args["manifest"][field] = value;
        assert_rejected(verify_combined(&args), code, reason);
    }
}

#[test]
fn verification_rejects_external_trust_configuration_and_excess_metadata() {
    let missing = UpdateVerifier::from_config("1.0.0", TARGET, "", HOST).unwrap_err();
    assert_rejected(Err(missing), ErrorCode::NotInitialized, "not_configured");
    let weak = format!("fixture={}", "00".repeat(32));
    let invalid_key = UpdateVerifier::from_config("1.0.0", TARGET, &weak, HOST).unwrap_err();
    assert_rejected(Err(invalid_key), ErrorCode::NotInitialized, "public_key");

    let mut outer_injection = package();
    outer_injection["trusted_keys"] = json!({ "fixture": PUBLIC_KEY });
    let mut manifest_injection = package();
    manifest_injection["manifest"]["expected_component"] = json!("other");
    let mut oversized = package();
    oversized["manifest"]["source"] = json!("x".repeat(4097));
    for args in [outer_injection, manifest_injection, oversized] {
        assert_rejected(
            verify_combined(&args),
            ErrorCode::InvalidParams,
            "invalid_artifact",
        );
    }
}
