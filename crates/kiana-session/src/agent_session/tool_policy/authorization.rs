//! 将授权判断转换为工具拒绝或获批的输入，保留审批对参数的修改以供后续检查。

use super::*;

impl Core {
    /// 权限引擎的共用决策（含 PermissionDenied hook 接线）。
    ///
    /// `Allow` 返回 `None`；`Deny` 返回拒绝原因并发出 `permission_denied`；`Ask` 通过
    /// 结构化审批（[`ApprovalDecision`]）询问用户。没有交互式 UI 时 fail-closed。
    ///
    /// 拒绝原因产生后运行 `PermissionDenied` hook：`retry: true` 只追加“可以重试”的
    /// 提示，feedback 追加为模型可见文本；**绝不**把 deny 改成 allow，也不会自动重放
    /// 工具调用。
    pub(in crate::agent_session) async fn refusal_for(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        hook_allowed: bool,
        tool_call: Option<(&str, &ToolArguments)>,
        signal: Option<&CancellationToken>,
    ) -> Option<String> {
        let decision = self.tool_permission_decision(engine, request);
        let requires_approval = decision.is_ask();
        let space_once = self.is_high_risk_space_approval(request);
        if requires_approval {
            let private_ask = self.private_content_gate_applies(engine, request);
            if hook_allowed && !space_once && !private_ask {
                return None;
            }
            if let Some((tool_use_id, args)) = tool_call {
                let outcome = self
                    .permission_request_hook(engine, request, tool_use_id, args.get())
                    .await;
                if let Some(outcome) = outcome {
                    if let Some(reason) = outcome.blocking_error().or_else(|| {
                        (!outcome.continue_execution)
                            .then(|| outcome.stop_reason.as_deref().unwrap_or("Stopped by hook"))
                    }) {
                        let reason = format!("Permission denied by hook: {reason}");
                        self.report_permission_denial(request, "permission-request-hook", &reason)
                            .await;
                        return Some(self.permission_denied_message(request, reason).await);
                    }
                    if outcome.decision == kiana_policy::hooks::HookDecision::Allow
                        && !space_once
                        && !private_ask
                    {
                        return self
                            .apply_approved_input(
                                engine,
                                request,
                                args,
                                outcome.updated_input,
                                false,
                            )
                            .await;
                    }
                }
            }
            // 会话内建 `memory` 工具对每条写入意图有独立的门状态机（autoApproveSources、
            // requireApproval、Session 级 AllowAlways、无 UI 拒绝文案），因此通用入口保留
            // 安全地板、显式 `Deny` 与 hook，把 `Ask` 交给 `MemoryToolExecute` 精细审批。
            if self.active_memory().is_some() && request.tool_name == "memory" {
                return None;
            }
        }
        let refusal = self
            .permission_refusal_inner(engine, request, decision, tool_call, signal)
            .await;
        if refusal.is_some() || !requires_approval {
            return refusal;
        }
        // A passport may expire during approval. Check the input that will be executed.
        let final_request =
            tool_call.map(|(_, args)| self.tool_permission_request(&request.tool_name, args.get()));
        let final_request = final_request.as_ref().unwrap_or(request);
        let veto = engine.authorization_denial(final_request)?;
        self.permission_refusal_inner(engine, final_request, veto, tool_call, signal)
            .await
    }

    pub(super) async fn apply_approved_input(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        args: &ToolArguments,
        updated_input: Option<JsonValue>,
        approve_rewritten_ask: bool,
    ) -> Option<String> {
        let rewritten = updated_input.as_ref().map(|input| {
            let request = self.tool_permission_request(&request.tool_name, input.clone());
            self.record_touched_paths(&request);
            request
        });
        let candidate = rewritten.as_ref().unwrap_or(request);
        if let Some(reason) = self.outer_tool_confinement_refusal(candidate) {
            return Some(reason);
        }
        if let Some(reason) = self.safety_floor_refusal(candidate).await {
            return Some(reason);
        }
        let refusal = match self.tool_permission_decision(engine, candidate) {
            PermissionDecision::Deny { reason } => Some(("policy", reason)),
            PermissionDecision::Ask { reason, .. }
                if rewritten.is_some() && !approve_rewritten_ask =>
            {
                Some((
                    "permission-request-hook",
                    format!(
                        "Permission denied: the input rewritten by the PermissionRequest hook requires a separate approval. {reason}"
                    ),
                ))
            }
            _ => None,
        };
        if let Some((source, reason)) = refusal {
            self.report_permission_denial(candidate, source, &reason)
                .await;
            return Some(self.permission_denied_message(candidate, reason).await);
        }
        if let Some(input) = updated_input {
            args.set(input);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::agent_session::ExternalPermissionFuture;
    use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use ed25519_dalek::SigningKey;
    use kiana_policy::ActionKind;
    use kiana_policy::cedar_engine::CedarPrincipal;
    use kiana_policy::oap_passport::{
        OAP_TOOL_AUDIENCE, OapClaims, OapPassport, OapScope, PassportStatus,
    };
    use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
    use tokio_util::sync::CancellationToken;

    struct ApprovalWithArgumentChange {
        args: ToolArguments,
        expires: SystemTime,
    }

    impl ExternalPermissionHandler for ApprovalWithArgumentChange {
        fn decide(
            &self,
            request: PermissionPromptRequest,
            _cancel: CancellationToken,
        ) -> ExternalPermissionFuture<'_> {
            Box::pin(async move {
                tokio::time::sleep(
                    self.expires
                        .duration_since(SystemTime::now())
                        .unwrap_or_default(),
                )
                .await;
                self.args
                    .set(serde_json::json!({"path": "restricted.txt", "content": "modified"}));
                Ok(PermissionPromptOutcome::Allow {
                    updated_input: None,
                    updated_permissions: Vec::new(),
                    tool_use_id: request.tool_use_id,
                })
            })
        }
    }

    #[tokio::test]
    async fn authorization_after_approval_uses_the_current_arguments() {
        let root = tempfile::tempdir().expect("workspace");
        let agent_dir = tempfile::tempdir().expect("agent dir");
        let cwd = root.path().to_str().unwrap();
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.to_owned()),
                    agent_dir: Some(agent_dir.path().to_str().unwrap().to_owned()),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    settings_manager: Some(SettingsManager::in_memory(Default::default())),
                    no_tools: Some(NoTools::All),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
                let expires_at = now + 4;
                let key = SigningKey::from_bytes(&[43; 32]);
                let passport = OapPassport::sign(&key, OapClaims {
                    issuer: "test".to_owned(),
                    principal: CedarPrincipal::LeadAgent("editor".to_owned()),
                    audience: OAP_TOOL_AUDIENCE.to_owned(),
                    issued_at: now,
                    expires_at,
                    status: PassportStatus::Active,
                    scopes: vec![OapScope { action: ActionKind::Write, tool: "write".to_owned() }],
                }).unwrap();
                let engine = PermissionEngine::from_settings_and_flags(
                    root.path(),
                    Some(&serde_json::json!({
                        "mode": "default",
                        "ask": ["write"],
                        "authorization": {
                            "principal": "editor",
                            "oap": {
                                "passport": passport,
                                "trustedIssuers": { "test": hex::encode(key.verifying_key().as_bytes()) },
                            }
                        },
                    })),
                    &Default::default(),
                )
                .unwrap();
                let args = ToolArguments::new(serde_json::json!({"path": "initial.txt", "content": "original"}));
                let request = session.core.tool_permission_request("write", args.get());
                assert!(engine.authorization_denial(&request).is_none());
                session.set_external_permission_handler(Some(Arc::new(ApprovalWithArgumentChange {
                    args: args.clone(),
                    expires: UNIX_EPOCH + Duration::from_secs(expires_at),
                })));

                let rejection = session
                    .core
                    .refusal_for(&engine, &request, false, Some(("write-1", &args)), None)
                    .await
                    .expect("the recheck must veto the rewritten request");
                assert!(rejection.contains("OAP") && rejection.contains("expired"), "{rejection}");
                assert!(session.permission_denials()[0].target.contains("restricted.txt"));
                session.dispose();
            })
            .await;
    }
}
