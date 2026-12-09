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

struct VerifyingBackend(UpdateVerifier);

impl Backend for VerifyingBackend {
    fn update_verifier(&self) -> Result<&UpdateVerifier, ProtocolError> {
        Ok(&self.0)
    }
}

fn backend() -> VerifyingBackend {
    VerifyingBackend(
        UpdateVerifier::from_config("1.0.0", TARGET, &format!("fixture={PUBLIC_KEY}"), HOST)
            .unwrap(),
    )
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

fn verify(backend: &impl Backend, package: Value) -> Result<Value, ProtocolError> {
    CommandName::VerifyUpdatePackage
        .decode(package)
        .map_err(ProtocolError::new)?
        .dispatch(backend)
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
        verify(&backend(), package()).unwrap(),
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
fn forged_unsigned_and_tampered_candidates_never_return_verified_metadata() {
    let backend = backend();
    for signature in ["", FORGED_SIGNATURE] {
        let mut args = package();
        args["manifest"]["signature"] = json!(signature);
        assert_rejected(verify(&backend, args), ErrorCode::TokenInvalid, "signature");
    }
    let mut args = package();
    args["manifest"]["source"] = json!(format!("https://{HOST}/changed"));
    assert_rejected(verify(&backend, args), ErrorCode::TokenInvalid, "signature");
    let mut args = package();
    args["artifact_hex"] = json!("4142");
    assert_rejected(verify(&backend, args), ErrorCode::Invalid, "digest");
    let mut args = package();
    args["artifact_hex"] = json!("zz");
    assert_rejected(
        verify(&backend, args),
        ErrorCode::InvalidParams,
        "invalid_artifact",
    );
}

#[test]
fn verification_rejects_outside_sources_wrong_bindings_and_disabled_releases() {
    let backend = backend();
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
        assert_rejected(verify(&backend, args), code, reason);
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
        assert_eq!(
            CommandName::VerifyUpdatePackage.decode(args).unwrap_err(),
            ErrorCode::InvalidParams,
        );
    }
}
