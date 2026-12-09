use std::sync::OnceLock;

use kiana_desktop_core::update_policy::{
    Ed25519SignatureVerifier, UpdateError, UpdateManifest, UpdatePolicy,
};
use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};
use serde::Deserialize;
use serde_json::{Value, json};

pub const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data: blob:; worker-src 'self' blob:; connect-src ipc: http://ipc.localhost https://ipc.localhost http://127.0.0.1:* ws://127.0.0.1:* data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
pub const TAURI_CONFIG: &str = include_str!("../tauri.conf.json");
const MAX_ARTIFACT_HEX_BYTES: usize = 2 * 128 * 1024 * 1024;
const UPDATE_COMPONENT: &str = env!("CARGO_PKG_NAME");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyUpdatePackage {
    manifest: UpdateManifest,
    artifact_hex: String,
}

impl VerifyUpdatePackage {
    pub fn decode(args: Value) -> Result<Self, ErrorCode> {
        let manifest = args["manifest"]
            .as_object()
            .ok_or(ErrorCode::InvalidParams)?;
        if manifest.keys().any(|key| {
            !matches!(
                key.as_str(),
                "version"
                    | "source"
                    | "sha256"
                    | "signature"
                    | "kill_switch"
                    | "target_triple"
                    | "component"
                    | "key_id"
            )
        }) {
            return Err(ErrorCode::InvalidParams);
        }
        let package: Self = serde_json::from_value(args).map_err(|_| ErrorCode::InvalidParams)?;
        package.validate_sizes()?;
        Ok(package)
    }

    fn validate_sizes(&self) -> Result<(), ErrorCode> {
        let manifest = &self.manifest;
        if self.artifact_hex.len() > MAX_ARTIFACT_HEX_BYTES
            || manifest.version.len() > 256
            || manifest.source.len() > 4096
            || manifest.sha256.len() > 64
            || manifest.signature.len() > 128
            || manifest.target_triple.len() > 128
            || manifest.component.len() > 128
            || manifest.key_id.len() > 128
        {
            return Err(ErrorCode::InvalidParams);
        }
        Ok(())
    }
}

pub struct VerifiedUpdate {
    version: String,
    target_triple: String,
    component: String,
    key_id: String,
}

impl VerifiedUpdate {
    pub fn into_value(self) -> Value {
        json!({
            "state": "verified",
            "version": self.version,
            "target_triple": self.target_triple,
            "component": self.component,
            "key_id": self.key_id,
        })
    }
}

/// Verification of a candidate is bound to trusted main-process configuration.
#[derive(Debug)]
pub struct UpdateVerifier {
    current_version: String,
    policy: UpdatePolicy,
    signatures: Ed25519SignatureVerifier,
}

impl UpdateVerifier {
    pub fn application() -> Result<&'static Self, ProtocolError> {
        static VERIFIER: OnceLock<Result<UpdateVerifier, ProtocolError>> = OnceLock::new();
        VERIFIER
            .get_or_init(|| {
                Self::from_config(
                    env!("CARGO_PKG_VERSION"),
                    env!("KIANA_DESKTOP_TARGET"),
                    option_env!("KIANA_DESKTOP_UPDATE_KEYS").unwrap_or_default(),
                    option_env!("KIANA_DESKTOP_UPDATE_HTTPS_HOSTS").unwrap_or_default(),
                )
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The release build supplies comma-separated `id=hex` keys and bare HTTPS hostnames.
    pub fn from_config(
        current_version: &str,
        target_triple: &str,
        key_config: &str,
        https_hosts: &str,
    ) -> Result<Self, ProtocolError> {
        if key_config.trim().is_empty() || https_hosts.trim().is_empty() {
            return Err(update_rejection(
                ErrorCode::NotInitialized,
                "not_configured",
            ));
        }
        let signatures = key_config
            .split(',')
            .map(|entry| {
                let (id, hex_key) = entry.trim().split_once('=')?;
                if hex_key.len() != 64 {
                    return None;
                }
                Some((id, decode_hex(hex_key)?))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| update_failure(UpdateError::PublicKey))?;
        let signatures = Ed25519SignatureVerifier::new(signatures).map_err(update_failure)?;
        let https_hosts: Vec<_> = https_hosts.split(',').map(str::trim).collect();
        if https_hosts.iter().any(|host| {
            host.is_empty()
                || !host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        }) {
            return Err(update_failure(UpdateError::Source));
        }
        Ok(Self {
            current_version: current_version.into(),
            policy: UpdatePolicy {
                https_hosts: https_hosts.into_iter().map(str::to_owned).collect(),
                target_triple: target_triple.into(),
                component: UPDATE_COMPONENT.into(),
                ..UpdatePolicy::default()
            },
            signatures,
        })
    }

    pub fn verify(&self, package: &VerifyUpdatePackage) -> Result<VerifiedUpdate, ProtocolError> {
        package.validate_sizes().map_err(ProtocolError::new)?;
        let artifact = decode_hex(&package.artifact_hex)
            .ok_or_else(|| update_rejection(ErrorCode::InvalidParams, "invalid_artifact"))?;
        let staged = self
            .policy
            .stage(
                &self.current_version,
                package.manifest.clone(),
                artifact,
                &self.signatures,
            )
            .map_err(update_failure)?;
        let manifest = staged.manifest();
        Ok(VerifiedUpdate {
            version: manifest.version.clone(),
            target_triple: manifest.target_triple.clone(),
            component: manifest.component.clone(),
            key_id: manifest.key_id.clone(),
        })
    }
}

fn decode_hex(input: &str) -> Option<Vec<u8>> {
    let (pairs, remainder) = input.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|&[high, low]| Some((hex_nibble(high)? << 4) | hex_nibble(low)?))
        .collect()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn update_failure(error: UpdateError) -> ProtocolError {
    let (code, reason) = match error {
        UpdateError::Disabled => (ErrorCode::FeatureDeferred, "disabled"),
        UpdateError::InvalidVersion => (ErrorCode::InvalidParams, "invalid_version"),
        UpdateError::Downgrade => (ErrorCode::Conflict, "downgrade"),
        UpdateError::Source => (ErrorCode::CapabilityDenied, "source"),
        UpdateError::Binding => (ErrorCode::CapabilityDenied, "binding"),
        UpdateError::PublicKey => (ErrorCode::NotInitialized, "public_key"),
        UpdateError::Digest => (ErrorCode::Invalid, "digest"),
        UpdateError::Signature => (ErrorCode::TokenInvalid, "signature"),
        UpdateError::HealthCheck
        | UpdateError::PendingBackup
        | UpdateError::Rollback(_)
        | UpdateError::Io(_) => (ErrorCode::Invalid, "io"),
    };
    update_rejection(code, reason)
}

fn update_rejection(code: ErrorCode, reason: &str) -> ProtocolError {
    ProtocolError::with_data(code, json!({ "update_error": reason }))
}

pub fn validate_csp(config: &str) -> Result<(), &'static str> {
    let config: Value = serde_json::from_str(config).map_err(|_| "invalid Tauri config")?;
    if config.pointer("/app/security/csp").and_then(Value::as_str) == Some(CSP) {
        Ok(())
    } else {
        Err("Tauri CSP differs from golden")
    }
}

pub fn validate_window(label: &str) -> Result<(), ErrorCode> {
    if label == "main" {
        Ok(())
    } else {
        Err(ErrorCode::CapabilityDenied)
    }
}
