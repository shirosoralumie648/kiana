//! 宿主管理的代理护照与可独立验签的权限审计收据。

use std::sync::{Arc, RwLock};
use std::{collections::BTreeMap, fmt};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use kiana_json::canonical::stringify_canonical_lexical;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{PermissionDecision, PermissionRequest, RuleDecision};

mod authorization;

pub use authorization::{OAP_TOOL_AUDIENCE, OapClaims, OapPassport, OapScope, OapValidationError};

/// 按授权收紧顺序排列的护照状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PassportStatus {
    Active,
    Suspended,
    Revoked,
}

/// 从低到高排列的 OAP 保障等级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AssuranceLevel {
    L0,
    L1,
    L2,
    L3,
    #[serde(rename = "l4fin")]
    L4Fin,
}

/// 宿主签发的代理护照。状态检查会纳入祖先的限制。
#[derive(Debug, Clone)]
pub struct AgentPassport {
    agent_id: String,
    assurance_level: AssuranceLevel,
    ancestors: Vec<String>,
    statuses: Arc<RwLock<BTreeMap<String, PassportStatus>>>,
}

impl AgentPassport {
    /// 由宿主为已认证的身份签发根护照。
    pub fn issue(
        agent_id: impl Into<String>,
        status: PassportStatus,
        assurance_level: AssuranceLevel,
    ) -> Result<Self, OapError> {
        let agent_id = agent_id.into();
        if agent_id.trim().is_empty() {
            return Err(OapError::InvalidAgentId);
        }
        Ok(Self {
            statuses: Arc::new(RwLock::new(BTreeMap::from([(agent_id.clone(), status)]))),
            agent_id,
            assurance_level,
            ancestors: Vec::new(),
        })
    }

    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }
    pub fn assurance_level(&self) -> AssuranceLevel {
        self.assurance_level
    }

    pub fn parent_agent_id(&self) -> Option<&str> {
        self.ancestors.first().map(String::as_str)
    }

    pub fn status(&self) -> PassportStatus {
        self.statuses
            .read()
            .map_or(PassportStatus::Revoked, |statuses| {
                self.effective_status(&statuses)
            })
    }

    /// 更新宿主管理的状态。吊销后无法恢复。
    pub fn set_status(&self, status: PassportStatus) -> Result<(), OapError> {
        let mut statuses = self
            .statuses
            .write()
            .map_err(|_| OapError::InactivePassport)?;
        let current = statuses
            .get_mut(&self.agent_id)
            .ok_or(OapError::InactivePassport)?;
        if *current == PassportStatus::Revoked && status != PassportStatus::Revoked {
            return Err(OapError::InactivePassport);
        }
        *current = status;
        Ok(())
    }

    /// 仅从有效的护照委派，且子代理的保障等级不得提高。
    pub fn delegate(
        &self,
        agent_id: impl Into<String>,
        assurance_level: AssuranceLevel,
    ) -> Result<Self, OapError> {
        let agent_id = agent_id.into();
        let mut statuses = self
            .statuses
            .write()
            .map_err(|_| OapError::InactivePassport)?;
        if self.effective_status(&statuses) != PassportStatus::Active {
            return Err(OapError::InactivePassport);
        }
        if assurance_level > self.assurance_level() {
            return Err(OapError::AssuranceEscalation);
        }
        if agent_id.trim().is_empty() || statuses.contains_key(&agent_id) {
            return Err(OapError::InvalidAgentId);
        }
        statuses.insert(agent_id.clone(), PassportStatus::Active);
        Ok(Self {
            agent_id,
            assurance_level,
            ancestors: self.lineage().cloned().collect(),
            statuses: Arc::clone(&self.statuses),
        })
    }

    fn lineage(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.agent_id).chain(&self.ancestors)
    }

    fn effective_status(&self, statuses: &BTreeMap<String, PassportStatus>) -> PassportStatus {
        self.lineage()
            .map(|id| statuses.get(id).copied().unwrap_or(PassportStatus::Revoked))
            .fold(PassportStatus::Active, std::cmp::max)
    }
}

/// 签名覆盖的审计字段。参数及工作目录由请求摘要绑定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionReceiptPayload {
    pub call_id: String,
    pub agent_id: String,
    pub parent_agent_id: Option<String>,
    pub status: PassportStatus,
    pub assurance_level: AssuranceLevel,
    pub tool_name: String,
    pub request_sha256: String,
    pub decision: RuleDecision,
    pub reason: String,
}

impl PermissionReceiptPayload {
    /// 核对已验签收据是否对应宿主预期的主体和调用。
    pub fn matches_call(&self, agent_id: &str, call_id: &str, request: &PermissionRequest) -> bool {
        self.agent_id == agent_id
            && self.call_id == call_id
            && request_sha256(request).is_ok_and(|digest| digest == self.request_sha256)
    }

    fn signing_message(&self) -> Result<String, OapError> {
        let json = serde_json::to_value(self).map_err(|_| OapError::PayloadEncoding)?;
        let canonical = stringify_canonical_lexical(&json);
        Ok(format!("kiana:permission-receipt:v1\0{canonical}"))
    }
}

/// Ed25519 权限收据。验签使用宿主持有的信任公钥。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedPermissionReceipt {
    payload: PermissionReceiptPayload,
    signature: String,
}

impl SignedPermissionReceipt {
    /// 宿主记录一次权限结论。`call_id` 由宿主为每次调用唯一分配。
    pub fn sign(
        signing_key: &SigningKey,
        passport: &AgentPassport,
        call_id: &str,
        request: &PermissionRequest,
        decision: &PermissionDecision,
    ) -> Result<Self, OapError> {
        if call_id.trim().is_empty() {
            return Err(OapError::InvalidCallId);
        }
        let status = passport.status();
        if decision.is_allow() && status != PassportStatus::Active {
            return Err(OapError::InactivePassport);
        }
        let payload = PermissionReceiptPayload {
            call_id: call_id.to_owned(),
            agent_id: passport.agent_id().to_owned(),
            parent_agent_id: passport.parent_agent_id().map(str::to_owned),
            status,
            assurance_level: passport.assurance_level(),
            tool_name: request.tool_name.clone(),
            request_sha256: request_sha256(request)?,
            decision: match decision {
                PermissionDecision::Allow { .. } => RuleDecision::Allow,
                PermissionDecision::Ask { .. } => RuleDecision::Ask,
                PermissionDecision::Deny { .. } => RuleDecision::Deny,
            },
            reason: decision.reason().to_owned(),
        };
        let signature = signing_key.sign(payload.signing_message()?.as_bytes());
        Ok(Self {
            payload,
            signature: hex::encode(signature.to_bytes()),
        })
    }

    /// 校验历史审计记录的真实性。调用前仍需用当前护照和策略做授权决策。
    pub fn verify(
        &self,
        trusted_key: &VerifyingKey,
    ) -> Result<&PermissionReceiptPayload, OapError> {
        let mut bytes = [0; Signature::BYTE_SIZE];
        hex::decode_to_slice(&self.signature, &mut bytes)
            .map_err(|_| OapError::InvalidSignature)?;
        let message = self.payload.signing_message()?;
        trusted_key
            .verify_strict(message.as_bytes(), &Signature::from_bytes(&bytes))
            .map_err(|_| OapError::InvalidSignature)?;
        Ok(&self.payload)
    }
}

fn canonical_digest_value(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Null => serde_json::json!(["null"]),
        serde_json::Value::Bool(flag) => serde_json::json!(["bool", flag]),
        serde_json::Value::String(text) => serde_json::json!(["str", text]),
        serde_json::Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                serde_json::json!(["i64", value])
            } else if let Some(value) = number.as_u64() {
                serde_json::json!(["u64", value])
            } else {
                serde_json::json!(["f64", number.as_f64().map(f64::to_bits)])
            }
        }
        serde_json::Value::Array(items) => serde_json::json!([
            "arr",
            items.iter().map(canonical_digest_value).collect::<Vec<_>>()
        ]),
        serde_json::Value::Object(map) => serde_json::json!([
            "obj",
            map.iter()
                .map(|(key, val)| (key.clone(), canonical_digest_value(val)))
                .collect::<serde_json::Map<String, serde_json::Value>>()
        ]),
    }
}

fn request_sha256(request: &PermissionRequest) -> Result<String, OapError> {
    let invocation = serde_json::json!({
        "action": request.action,
        "args": canonical_digest_value(&request.args),
        "builtin": request.builtin,
        "command": request.command,
        "cwd": hex::encode(request.cwd.as_os_str().as_encoded_bytes()),
        "tool_name": request.tool_name,
    });
    let canonical = stringify_canonical_lexical(&invocation);
    Ok(hex::encode(Sha256::digest(canonical.as_bytes())))
}

/// 护照委派、收据签发或验签时的失败原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OapError {
    InvalidAgentId,
    InvalidCallId,
    AssuranceEscalation,
    InactivePassport,
    PayloadEncoding,
    InvalidSignature,
}

impl fmt::Display for OapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for OapError {}
