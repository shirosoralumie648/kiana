//! 单机出站准入。宿主在发送前提交当前权限，并通过同一入口检查每次重定向。

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, Ipv6Addr};

use kiana_policy::PermissionRule;
use serde_json::json;

use crate::work_d1::AttemptKey;
use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::{WorkUid, canonical_json_digest, canonical_json_string};

use super::PolicyRevision;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum EgressChannel {
    HttpNetwork,
    ShellCommand,
    SubprocessWorker,
    McpServer { server_name: String },
}

impl EgressChannel {
    fn audit_name(&self) -> &'static str {
        match self {
            Self::HttpNetwork => "http_network",
            Self::ShellCommand => "shell_command",
            Self::SubprocessWorker => "subprocess_worker",
            Self::McpServer { .. } => "mcp_server",
        }
    }
}

/// 授权中的路径为段前缀，发送时为实际请求路径。端口始终显式保存。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EgressDestination {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path_prefix: Option<String>,
    pub data_scope: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unknown or ambiguous egress destination")]
pub struct InvalidDestination;

impl EgressDestination {
    pub fn new(
        scheme: &str,
        host: &str,
        port: Option<u16>,
        path_prefix: Option<String>,
        data_scope: impl Into<String>,
    ) -> Result<Self, InvalidDestination> {
        let scheme = scheme.to_ascii_lowercase();
        let default_port = match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => return Err(InvalidDestination),
        };
        let host = normalize_host(host)?;
        let port = port.unwrap_or(default_port);
        let data_scope = data_scope.into();
        if port == 0
            || !scope_name(&data_scope)
            || path_prefix.as_deref().is_some_and(|path| !valid_path(path))
        {
            return Err(InvalidDestination);
        }
        Ok(Self {
            scheme,
            host,
            port,
            path_prefix,
            data_scope,
        })
    }

    /// 解析绝对 HTTP(S) 地址。仅接受可无歧义重建的路径和 authority。
    pub fn from_http_url(
        url: &str,
        data_scope: impl Into<String>,
    ) -> Result<Self, InvalidDestination> {
        let (scheme, rest) = url.split_once("://").ok_or(InvalidDestination)?;
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let host_end = if authority.starts_with('[') {
            authority.find(']').ok_or(InvalidDestination)? + 1
        } else {
            authority.find(':').unwrap_or(authority.len())
        };
        let (host, port_suffix) = authority.split_at(host_end);
        let port = if port_suffix.is_empty() {
            None
        } else {
            let port = port_suffix.strip_prefix(':').ok_or(InvalidDestination)?;
            if !port.bytes().all(|byte| byte.is_ascii_digit())
                || (port.len() > 1 && port.starts_with('0'))
            {
                return Err(InvalidDestination);
            }
            Some(port.parse().map_err(|_| InvalidDestination)?)
        };
        let path = if path.is_empty() { "/" } else { path };
        Self::new(scheme, host, port, Some(path.into()), data_scope)
    }

    fn normalized(&self) -> Result<Self, InvalidDestination> {
        Self::new(
            &self.scheme,
            &self.host,
            Some(self.port),
            self.path_prefix.clone(),
            self.data_scope.clone(),
        )
    }

    fn request_target(&self) -> Result<Self, InvalidDestination> {
        let mut destination = self.normalized()?;
        destination.path_prefix.get_or_insert_with(|| "/".into());
        Ok(destination)
    }

    fn same_origin_and_scope(&self, other: &Self) -> bool {
        self.scheme == other.scheme
            && self.host == other.host
            && self.port == other.port
            && self.data_scope == other.data_scope
    }

    fn covers(&self, request: &Self) -> bool {
        self.same_origin_and_scope(request)
            && self.path_prefix.as_deref().is_none_or(|prefix| {
                let path = request.path_prefix.as_deref().unwrap_or("/");
                path == prefix
                    || path
                        .strip_prefix(prefix)
                        .is_some_and(|suffix| prefix.ends_with('/') || suffix.starts_with('/'))
            })
    }
}

fn normalize_host(host: &str) -> Result<String, InvalidDestination> {
    if let Some(address) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        let address: Ipv6Addr = address.parse().map_err(|_| InvalidDestination)?;
        return Ok(format!("[{address}]"));
    }
    if let Ok(address) = host.parse::<Ipv4Addr>() {
        return Ok(address.to_string());
    }
    let host = host.to_ascii_lowercase();
    let valid_label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    // 拒绝可被 HTTP 客户端解释为八进制、十六进制或缩写 IPv4 的主机。
    let last = host.rsplit('.').next().unwrap_or_default();
    if host.len() > 253
        || !host.split('.').all(valid_label)
        || last.bytes().all(|byte| byte.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(InvalidDestination);
    }
    Ok(host)
}

fn scope_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':'))
}

fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains("//")
        && !path.split('/').any(|segment| matches!(segment, "." | ".."))
        && path.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~')
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressGrant {
    pub work: WorkUid,
    pub run: RunId,
    pub attempt: AttemptKey,
    pub channel: EgressChannel,
    pub destination: EgressDestination,
    pub data_scope: String,
    pub policy_revision: PolicyRevision,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityIsolation {
    /// 宿主已经安装限制，执行器只能通过受控通道访问获准的目的地。
    Enforced,
    Unconstrained,
}

/// 宿主在派发时从当前 Run、权限版本和执行器能力构造的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressRequest {
    pub work: WorkUid,
    pub run: RunId,
    pub attempt: AttemptKey,
    pub channel: EgressChannel,
    pub destination: EgressDestination,
    pub policy_revision: PolicyRevision,
    pub isolation: CapabilityIsolation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EgressReason {
    InvalidDestination,
    InvalidContext,
    UnconstrainedCapability,
    NoCurrentGrant,
    AlreadyDispatched,
    RedirectDestinationChanged,
    RedirectOutsideGrant,
}

impl EgressReason {
    fn code(self) -> &'static str {
        match self {
            Self::InvalidDestination => "invalid_destination",
            Self::InvalidContext => "invalid_context",
            Self::UnconstrainedCapability => "unconstrained_capability",
            Self::NoCurrentGrant => "no_current_grant",
            Self::AlreadyDispatched => "already_dispatched",
            Self::RedirectDestinationChanged => "redirect_destination_changed",
            Self::RedirectOutsideGrant => "redirect_outside_grant",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum EgressDecision {
    Allowed,
    Denied(EgressReason),
    ReauthRequired {
        original: EgressDestination,
        next_hop: EgressDestination,
        reason: EgressReason,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DispatchKey {
    work: WorkUid,
    attempt: AttemptKey,
    channel: EgressChannel,
    destination: EgressDestination,
    policy_revision: PolicyRevision,
}

/// 单次已派发请求的回执，后续跳转沿用原授权边界。
#[derive(Debug)]
pub struct EgressReceipt {
    target: DispatchKey,
    grant: EgressGrant,
}

/// 单宿主出站门禁；同一上下文内的同一目标只派发一次。
#[derive(Default)]
pub struct EgressGate {
    dispatched: BTreeSet<DispatchKey>,
    audit: Vec<String>,
}

impl EgressGate {
    pub fn audit_log(&self) -> &[String] {
        &self.audit
    }

    /// 本地规则只描述调用本身的权限；出站必须匹配独立的当前授权。
    pub fn admit(
        &self,
        request: &EgressRequest,
        _local_fs_grants: &[PermissionRule],
        egress_grants: &[EgressGrant],
        now_ms: u64,
    ) -> EgressDecision {
        decision(self.authorize(request, egress_grants, now_ms, None))
    }

    /// 发送闭包必须使用给定的规范目标，并通过本门禁处理跳转。
    #[allow(clippy::result_large_err)]
    pub fn execute<T>(
        &mut self,
        request: &EgressRequest,
        _local_fs_grants: &[PermissionRule],
        egress_grants: &[EgressGrant],
        now_ms: u64,
        send: impl FnOnce(&EgressDestination) -> T,
    ) -> Result<(EgressReceipt, T), EgressDecision> {
        let result = self.authorize(request, egress_grants, now_ms, None);
        self.dispatch(request, result, send)
    }

    /// 检查当前权限和原始授权边界。改变来源或数据范围始终要求新授权。
    pub fn check_redirect_hop(
        &self,
        original: &EgressReceipt,
        next_hop: &EgressRequest,
        egress_grants: &[EgressGrant],
        now_ms: u64,
    ) -> EgressDecision {
        decision(self.authorize(next_hop, egress_grants, now_ms, Some(original)))
    }

    /// 在下一跳发送前复核权限，检查失败时不会调用发送闭包。
    #[allow(clippy::result_large_err)]
    pub fn execute_redirect_hop<T>(
        &mut self,
        original: &EgressReceipt,
        next_hop: &EgressRequest,
        egress_grants: &[EgressGrant],
        now_ms: u64,
        send: impl FnOnce(&EgressDestination) -> T,
    ) -> Result<(EgressReceipt, T), EgressDecision> {
        let result = self.authorize(next_hop, egress_grants, now_ms, Some(original));
        self.dispatch(next_hop, result, send)
    }

    #[allow(clippy::result_large_err)]
    fn authorize(
        &self,
        request: &EgressRequest,
        grants: &[EgressGrant],
        now_ms: u64,
        redirect: Option<&EgressReceipt>,
    ) -> Result<EgressReceipt, EgressDecision> {
        use EgressReason::*;

        if request.run != request.attempt.run
            || request.work.as_str().trim().is_empty()
            || request.run.0.trim().is_empty()
            || matches!(&request.channel, EgressChannel::McpServer { server_name } if !scope_name(server_name))
        {
            return Err(EgressDecision::Denied(InvalidContext));
        }
        if request.isolation == CapabilityIsolation::Unconstrained {
            return Err(EgressDecision::Denied(UnconstrainedCapability));
        }
        let destination = request
            .destination
            .request_target()
            .map_err(|_| EgressDecision::Denied(InvalidDestination))?;
        if let Some(original) = redirect {
            let reauth = |reason| EgressDecision::ReauthRequired {
                original: original.target.destination.clone(),
                next_hop: destination.clone(),
                reason,
            };
            if request.channel != EgressChannel::HttpNetwork
                || original.target.channel != request.channel
                || original.target.work != request.work
                || original.target.attempt != request.attempt
                || original.target.policy_revision != request.policy_revision
                || !self.dispatched.contains(&original.target)
            {
                return Err(EgressDecision::Denied(InvalidContext));
            }
            if !original
                .target
                .destination
                .same_origin_and_scope(&destination)
            {
                return Err(reauth(RedirectDestinationChanged));
            }
            if !original.grant.destination.covers(&destination) {
                return Err(reauth(RedirectOutsideGrant));
            }
        }
        let grant = grants
            .iter()
            .filter(|grant| {
                grant.work == request.work
                    && grant.run == request.run
                    && grant.attempt == request.attempt
                    && grant.channel == request.channel
                    && grant.data_scope == destination.data_scope
                    && grant.policy_revision == request.policy_revision
                    && now_ms < grant.expires_at_ms
            })
            .filter_map(|grant| {
                let mut grant = grant.clone();
                grant.destination = grant.destination.normalized().ok()?;
                Some(grant)
            })
            .find(|grant| {
                grant.destination.covers(&destination)
                    && redirect.is_none_or(|original| original.grant == *grant)
            })
            .ok_or(EgressDecision::Denied(NoCurrentGrant))?;
        let target = DispatchKey {
            work: request.work.clone(),
            attempt: request.attempt.clone(),
            channel: request.channel.clone(),
            destination,
            policy_revision: request.policy_revision,
        };
        if self.dispatched.contains(&target) {
            return Err(EgressDecision::Denied(AlreadyDispatched));
        }
        Ok(EgressReceipt { target, grant })
    }

    #[allow(clippy::result_large_err)]
    fn dispatch<T>(
        &mut self,
        request: &EgressRequest,
        result: Result<EgressReceipt, EgressDecision>,
        send: impl FnOnce(&EgressDestination) -> T,
    ) -> Result<(EgressReceipt, T), EgressDecision> {
        let (outcome, reason) = match &result {
            Ok(_) => ("dispatched", None),
            Err(EgressDecision::Denied(reason)) => ("denied", Some(reason.code())),
            Err(EgressDecision::ReauthRequired { reason, .. }) => {
                ("reauth_required", Some(reason.code()))
            }
            Err(EgressDecision::Allowed) => unreachable!("allowed dispatch has a receipt"),
        };
        // 审计只保留受控分类和目标摘要，发送参数及凭据不进入日志。
        let origin_digest = result.as_ref().ok().map(|receipt| {
            let target = &receipt.target.destination;
            canonical_json_digest(&json!([target.scheme, target.host, target.port]))
        });
        self.audit.push(canonical_json_string(&json!({
            "kind": "work_d4.egress",
            "channel": request.channel.audit_name(),
            "outcome": outcome,
            "reason": reason,
            "originDigest": origin_digest,
            "policyRevision": request.policy_revision.0.to_string(),
        })));
        let receipt = result?;
        self.dispatched.insert(receipt.target.clone());
        let output = send(&receipt.target.destination);
        Ok((receipt, output))
    }
}

fn decision(result: Result<EgressReceipt, EgressDecision>) -> EgressDecision {
    match result {
        Ok(_) => EgressDecision::Allowed,
        Err(denied) => denied,
    }
}
