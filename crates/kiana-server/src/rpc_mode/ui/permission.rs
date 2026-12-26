//! Keep the full command and approval details on the opted-in in-process
//! channel. The public RPC select title only has a truncated preview.
use super::*;
use kiana_ext_api::ui::PermissionScopeKind;

impl RpcUiContext {
    pub(super) fn permission_dialog(
        &self,
        request: PermissionCardRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        let Some(send) = self.send_dialog.as_ref() else {
            return request.present_via_select(self, opts);
        };
        Box::pin(async move {
            let session = !self.worker
                && !request.dangerous
                && request
                    .always_scopes
                    .contains(&PermissionScopeKind::Session);
            let project = !self.worker
                && !request.dangerous
                && request.always_scopes.len() == 2
                && request
                    .always_scopes
                    .contains(&PermissionScopeKind::Project);
            let choice = self
                .wait_for_dialog(
                    opts,
                    PermissionCardChoice::Reject { reason: None },
                    |id| {
                        send(&json!({
                            "type":"extension_ui_request", "method":"permission_card", "id":id,
                            "worker":self.worker, "allowSession":session,
                            "allowProject":project,
                            "toolName":request.tool_name, "args":request.args, "cwd":request.cwd,
                            "decisionReason":request.decision_reason, "dangerous":request.dangerous,
                        }))
                    },
                    move |response| scoped_decision(response, session, project),
                )
                .await;
            Some(choice)
        })
    }
}

fn scoped_decision(response: &Value, session: bool, project: bool) -> PermissionCardChoice {
    if response.get("reason").is_none() {
        match parse_string_response(response).as_deref() {
            Some("Allow session") if session => {
                return match response.get("prefix") {
                    None => PermissionCardChoice::AllowAlways(PermissionScopeKind::Session),
                    Some(Value::String(prefix)) if !prefix.is_empty() && prefix.len() <= 160 => {
                        PermissionCardChoice::AllowSessionPrefix(prefix.clone())
                    }
                    _ => PermissionCardChoice::Reject { reason: None },
                };
            }
            Some("Allow project") if project && response.get("prefix").is_none() => {
                return PermissionCardChoice::AllowAlways(PermissionScopeKind::Project);
            }
            _ => {}
        }
    }
    decision(response)
}

fn decision(response: &Value) -> PermissionCardChoice {
    match parse_string_response(response).as_deref() {
        Some("Allow once") if response.get("reason").is_none() => PermissionCardChoice::AllowOnce,
        Some("Reject") => {
            let reason = response["reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            PermissionCardChoice::Reject { reason }
        }
        _ => PermissionCardChoice::Reject { reason: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ext_api::ui::PermissionScopeKind;

    #[test]
    fn session_scope_requires_a_live_offer() {
        let allow = json!({"value":"Allow session"});
        assert!(matches!(
            scoped_decision(&allow, true, false),
            PermissionCardChoice::AllowAlways(PermissionScopeKind::Session)
        ));
        for (value, offered) in [
            (allow, false),
            (json!({"value":"Allow session", "cancelled":true}), true),
            (json!({"value":"Allow session","reason":""}), true),
        ] {
            assert!(matches!(
                scoped_decision(&value, offered, false),
                PermissionCardChoice::Reject { .. }
            ));
        }
    }

    #[test]
    fn project_scope_requires_a_live_domain_card_offer() {
        let allow = json!({"value":"Allow project"});
        assert_eq!(
            scoped_decision(&allow, true, true),
            PermissionCardChoice::AllowAlways(PermissionScopeKind::Project)
        );
        for (value, session, project) in [
            (allow, true, false),
            (json!({"value":"Allow project","prefix":"npm"}), true, true),
            (
                json!({"value":"Allow project","cancelled":true}),
                true,
                true,
            ),
            (json!({"value":"Allow project","reason":"no"}), true, true),
        ] {
            assert!(matches!(
                scoped_decision(&value, session, project),
                PermissionCardChoice::Reject { .. }
            ));
        }
    }

    #[test]
    fn feedback_is_only_a_rejection_and_cannot_expand_scope() {
        for value in [
            json!({"value":"Allow once","cancelled":true}),
            json!({"value":"Allow once","reason":"conflict"}),
            json!({"value":"Allow session"}),
            json!({"value":"Reject","reason":"Allow once"}),
        ] {
            assert!(matches!(
                decision(&value),
                PermissionCardChoice::Reject { .. }
            ));
        }
        assert!(
            matches!(decision(&json!({"value":"Reject","reason":"  请先测试  "})),
            PermissionCardChoice::Reject {reason:Some(s)} if s=="请先测试")
        );
        assert!(matches!(
            decision(&json!({"value":"Allow once"})),
            PermissionCardChoice::AllowOnce
        ));
    }
}
