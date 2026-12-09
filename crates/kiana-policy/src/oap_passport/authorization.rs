use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use kiana_json::canonical::stringify_canonical_lexical;
use serde::{Deserialize, Serialize};

use super::PassportStatus;
use crate::cedar_engine::CedarPrincipal;
use crate::{ActionKind, PermissionRequest};

pub const OAP_TOOL_AUDIENCE: &str = "kiana-tool-authorization";

/// A grant for a single tool name and action classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OapScope {
    pub action: ActionKind,
    pub tool: String,
}

/// Claims signed by a host-trusted issuer. Times are Unix seconds in UTC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OapClaims {
    pub issuer: String,
    pub principal: CedarPrincipal,
    pub audience: String,
    pub issued_at: u64,
    pub expires_at: u64,
    pub status: PassportStatus,
    pub scopes: Vec<OapScope>,
}

impl OapClaims {
    pub fn allows(&self, request: &PermissionRequest) -> bool {
        self.scopes
            .iter()
            .any(|scope| scope.action == request.action && scope.tool == request.tool_name)
    }

    fn signing_message(&self) -> Result<String, OapValidationError> {
        let value = serde_json::to_value(self).map_err(|_| OapValidationError::ClaimsEncoding)?;
        let canonical = stringify_canonical_lexical(&value);
        Ok(format!("kiana:tool-passport:v1\0{canonical}"))
    }
}

/// An Ed25519 credential distinct from the signed permission audit receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OapPassport {
    claims: OapClaims,
    signature: String,
}

impl OapPassport {
    /// Issue a credential for a principal authenticated by the issuer.
    pub fn sign(key: &SigningKey, claims: OapClaims) -> Result<Self, OapValidationError> {
        let signature = key.sign(claims.signing_message()?.as_bytes());
        Ok(Self {
            claims,
            signature: hex::encode(signature.to_bytes()),
        })
    }

    /// An untrusted key selector. Use it only to look up a key in the host's trust store.
    pub fn issuer(&self) -> &str {
        &self.claims.issuer
    }

    pub fn verify(
        &self,
        key: &VerifyingKey,
        principal: &CedarPrincipal,
        now: u64,
    ) -> Result<&OapClaims, OapValidationError> {
        let mut bytes = [0; Signature::BYTE_SIZE];
        hex::decode_to_slice(&self.signature, &mut bytes)
            .map_err(|_| OapValidationError::InvalidSignature)?;
        let message = self.claims.signing_message()?;
        key.verify_strict(message.as_bytes(), &Signature::from_bytes(&bytes))
            .map_err(|_| OapValidationError::InvalidSignature)?;

        let claims = &self.claims;
        if claims.audience != OAP_TOOL_AUDIENCE {
            return Err(OapValidationError::InvalidAudience);
        }
        if claims.principal.id().trim().is_empty() || &claims.principal != principal {
            return Err(OapValidationError::PrincipalMismatch);
        }
        if claims.status != PassportStatus::Active {
            return Err(OapValidationError::InactivePassport);
        }
        if claims.issued_at > now || claims.issued_at >= claims.expires_at {
            return Err(OapValidationError::InvalidValidity);
        }
        if now >= claims.expires_at {
            return Err(OapValidationError::ExpiredPassport);
        }
        if claims.issuer.trim().is_empty()
            || claims.scopes.is_empty()
            || claims
                .scopes
                .iter()
                .any(|scope| scope.tool.trim().is_empty())
        {
            return Err(OapValidationError::InvalidClaims);
        }
        Ok(claims)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OapValidationError {
    #[error("passport claims could not be encoded")]
    ClaimsEncoding,
    #[error("invalid passport signature")]
    InvalidSignature,
    #[error("passport audience is invalid")]
    InvalidAudience,
    #[error("passport principal does not match the tool caller")]
    PrincipalMismatch,
    #[error("passport status is not active")]
    InactivePassport,
    #[error("passport validity interval is invalid")]
    InvalidValidity,
    #[error("passport has expired")]
    ExpiredPassport,
    #[error("passport claims are invalid")]
    InvalidClaims,
}
